//! Runs one bot script as a child process and keeps it running.
//!
//! - **Transport:** NDJSON over the child's stdin (server to bot) and stdout (bot to server);
//!   its stderr goes to the bot's sealed log, each line `[script] `, cut at a line cap and
//!   metered per second (over [`STDERR_LINES_PER_SECOND`] the rest of that second is counted,
//!   not kept); the supervisor's own notes are `[host] `.
//! - **Restarts:** a bot that exits, floods or stops answering pings is restarted after
//!   [`Backoff`] (1 s doubling to 60 s; a minute's good run starts it over).
//! - **Bounds:** a line longer than [`Limits::max_line`] is dropped; commands past
//!   [`Limits::rate`] a second answer `rate_limited`; events wait in a queue of
//!   [`Limits::event_queue`] and the ones that do not fit are dropped and counted, so a slow
//!   bot never holds the server up; output over [`Limits::flood_bytes`] a second for
//!   [`Limits::flood_seconds`] seconds in a row restarts the bot.
//! - **Graceful stop:** a stopped script gets a `stop` event and [`Limits::stop_grace`] to
//!   finish (its requests are still answered meanwhile); then it is killed.
//! - **Isolation:** its environment is cleared to a short allowlist, so no server secret
//!   (key file path, passphrase) reaches it, and its folder is its package. With
//!   [`Limits::run_as`] (a server assigns each bot its own `yappers-bot-<n>` user, Unix) it
//!   runs as that low-privilege user, which cannot read the server key, the control socket,
//!   the accounts or another bot's script and files; with [`Limits::sandbox`] (Linux, `bwrap`)
//!   it runs in its own PID namespace, unable to see or signal other processes; without
//!   either, it runs with the server user's rights. Its temporary files go to its own folder
//!   ([`Spec::tmp`]). docs/bots.md ("Security") says what
//!   is and is not isolated.
use crate::protocol::{self, ErrorCode, Incoming, Refusal};
use crate::rate::{Backoff, FloodMeter, TokenBucket};
use serde_json::Value;
use std::{
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, watch},
};

/// How long one request may run (a send waiting for the network) before it answers
/// `timed_out`; requests run one at a time per bot.
const REQUEST_DEADLINE: Duration = Duration::from_secs(120);
/// The bytes of one stderr line kept; the rest of a longer line is dropped.
const STDERR_LINE_BYTES: usize = 8 * 1024;
/// stderr lines kept per second; the rest of the second is counted in one `[host]` line.
pub const STDERR_LINES_PER_SECOND: u32 = 100;

/// The calling thread's `errno`, for the forked helper: no allocation, so it is safe to call
/// between `fork` and `_exit`.
#[cfg(unix)]
fn errno() -> libc::c_int {
    #[cfg(target_os = "linux")]
    // SAFETY: `__errno_location` returns this thread's valid errno pointer.
    unsafe {
        *libc::__errno_location()
    }
    #[cfg(target_vendor = "apple")]
    // SAFETY: `__error` returns this thread's valid errno pointer.
    unsafe {
        *libc::__error()
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }
}

/// A low-privilege user a script runs as (Unix): numeric ids, resolved by the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunAs {
    pub uid: u32,
    pub gid: u32,
}

pub use crate::account::BoxFuture;

/// What a bot's requests are executed by (the server's account, or a test double).
pub trait Host: Send + Sync + 'static {
    /// The `hello` line a (re)started bot gets first.
    fn hello(&self, bot: &str) -> BoxFuture<'_, Value>;
    /// Executes one request of `kind`; the answer is the reply's `result` or its refusal.
    /// One line of the bot's own log (its stderr, the supervisor's notes).
    fn log(&self, _line: &str) {}
    /// A stopped script could not be killed (logged, and counted for `status`).
    fn stop_failed(&self, line: &str) {
        self.log(line);
    }
    fn handle<'a>(
        &'a self,
        bot: &'a str,
        kind: &'a str,
        body: Value,
    ) -> BoxFuture<'a, Result<Value, Refusal>>;
    /// One run of the script ended (it exited, misbehaved or was stopped) and its process is
    /// gone; a restart greets the next run with [`Self::hello`] again.
    fn ended(&self) {}
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub rate: u32,
    pub max_line: usize,
    pub flood_bytes: u64,
    pub flood_seconds: u32,
    pub ping_interval: Duration,
    pub event_queue: usize,
    /// Run the script as this user (Unix); `None` runs it as the server user.
    pub run_as: Option<RunAs>,
    /// Run the script in its own PID namespace with `bwrap` (Linux), when no user of its own
    /// is available.
    pub sandbox: bool,
    /// The server's config folder, hidden by the sandbox (`control.sock`, `server.key`).
    pub config_dir: Option<std::path::PathBuf>,
    /// How long a stopped script has after its `stop` event before it is killed.
    pub stop_grace: Duration,
    /// The kv store's total unless the bot's own setting says otherwise; `None` is unlimited.
    pub kv_limit: Option<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            rate: 50,
            max_line: protocol::MAX_LINE,
            flood_bytes: 1024 * 1024,
            flood_seconds: 5,
            ping_interval: Duration::from_secs(30),
            event_queue: 1024,
            run_as: None,
            sandbox: false,
            config_dir: None,
            stop_grace: STOP_GRACE,
            kv_limit: Some(crate::kv::DEFAULT_LIMIT),
        }
    }
}

/// The default [`Limits::stop_grace`].
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// How to start a bot.
#[derive(Clone, Debug)]
pub struct Spec {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub dir: std::path::PathBuf,
    /// Extra environment beside the allowlist (tests only set it).
    pub env: Vec<(String, String)>,
    /// The script's own temporary folder (`TMPDIR`, `TMP`, `TEMP`), instead of the server's.
    pub tmp: Option<std::path::PathBuf>,
    /// The data folder's `bots` directory, whose SDKs a sandbox binds read-only.
    pub bots_dir: Option<std::path::PathBuf>,
    /// The server's config folder, which a sandbox hides.
    pub config_dir: Option<std::path::PathBuf>,
}

/// The environment a bot keeps from the server's: enough to find its runtime, nothing else.
const ENV_ALLOW: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "LANG",
    "LC_ALL",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "SystemRoot",
    "PATHEXT",
    "COMSPEC",
    "APPDATA",
    "LOCALAPPDATA",
];

/// A running bot's handle: its event queue and counters.
pub struct Handle {
    events: mpsc::Sender<Value>,
    pub dropped_events: Arc<AtomicU64>,
    pub starts: Arc<AtomicU64>,
    /// The running script's process id, 0 while none runs.
    pub pid: Arc<std::sync::atomic::AtomicU32>,
    stop: watch::Sender<bool>,
    /// C3: true once the supervisor task has confirmed the child is dead (or failed to stop it).
    finished: watch::Receiver<bool>,
}

impl Handle {
    /// Queues an event; a full queue drops it (counted), never waits. False when dropped.
    pub fn send_event(&self, event: Value) -> bool {
        let sent = self.offer_event(event);
        if !sent {
            self.dropped_events.fetch_add(1, Ordering::Relaxed);
        }
        sent
    }

    /// Queues an event its caller offers again when the queue has no room now: false then.
    pub(crate) fn offer_event(&self, event: Value) -> bool {
        self.events.try_send(event).is_ok()
    }

    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }

    /// C3: the supervisor's confirmation that its child is gone; false while one may run.
    pub fn finished(&self) -> watch::Receiver<bool> {
        self.finished.clone()
    }

    /// C3/C3a: waits for [`Self::finished`] without holding a lock, up to `timeout`.
    pub async fn wait_stopped(&self, timeout: Duration) -> bool {
        let mut finished = self.finished.clone();
        if *finished.borrow() {
            return true;
        }
        matches!(
            tokio::time::timeout(timeout, finished.wait_for(|done| *done)).await,
            Ok(Ok(_))
        )
    }

    /// How many times the bot was started, and how many events it missed.
    pub fn counters(&self) -> (u64, u64) {
        (
            self.starts.load(Ordering::Relaxed),
            self.dropped_events.load(Ordering::Relaxed),
        )
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A handle with no process behind it, and the events queued to it (tests stand in a script).
#[cfg(all(test, feature = "mcp"))]
pub(crate) fn detached_handle() -> (Handle, mpsc::Receiver<Value>) {
    let (events, queue) = mpsc::channel(64);
    let (stop, _stopped) = watch::channel(false);
    let (_finished, finished) = watch::channel(true);
    (
        Handle {
            events,
            dropped_events: Arc::new(AtomicU64::new(0)),
            starts: Arc::new(AtomicU64::new(0)),
            pid: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            stop,
            finished,
        },
        queue,
    )
}

/// Starts supervising `spec`; the bot runs until the handle is stopped or dropped.
pub fn spawn(spec: Spec, limits: Limits, host: Arc<dyn Host>) -> Handle {
    let (events, mut queue) = mpsc::channel(limits.event_queue.max(1));
    let (stop, mut stopped) = watch::channel(false);
    let (finished, finished_rx) = watch::channel(false);
    let starts = Arc::new(AtomicU64::new(0));
    let pid = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let handle = Handle {
        events,
        dropped_events: Arc::new(AtomicU64::new(0)),
        starts: Arc::clone(&starts),
        pid: Arc::clone(&pid),
        stop,
        finished: finished_rx,
    };
    // C3: the guard is created before the task can be dropped unpolled, so every exit path,
    // including an abort, confirms the supervisor is done.
    let finished = FinishedGuard(finished);
    tokio::spawn(async move {
        let _finished = finished;
        let mut backoff = Backoff::default();
        loop {
            if *stopped.borrow() {
                return;
            }
            let started = Instant::now();
            starts.fetch_add(1, Ordering::Relaxed);
            let ended = match start(&spec, &limits) {
                Ok(mut child) => {
                    pid.store(child.id().unwrap_or(0), Ordering::Relaxed);
                    let ended =
                        run(&spec, &limits, &host, &mut child, &mut queue, &mut stopped).await;
                    stop_child(child, &host).await;
                    pid.store(0, Ordering::Relaxed);
                    host.ended();
                    ended
                }
                Err(error) => Ended::Failed(format!("cannot start: {error}")),
            };
            match ended {
                Ended::Stopped => return,
                Ended::Failed(reason) => {
                    tracing::warn!(bot = %spec.name, %reason, "bot stopped; restarting");
                    host.log(&format!("[host] stopped: {reason}; restarting"));
                }
            }
            let wait = backoff.next(started.elapsed());
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                _ = stopped.changed() => return,
            }
        }
    });
    handle
}

/// C3: sends the supervisor's completion flag however its task ends.
struct FinishedGuard(watch::Sender<bool>);

impl Drop for FinishedGuard {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

/// The whole environment a script starts with, from the server's (`lookup`): the allowlist,
/// its name, and a test's extras. Nothing else of the server's environment passes.
pub fn script_env(
    spec: &Spec,
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<(String, std::ffi::OsString)> {
    let temp = ["TMPDIR", "TMP", "TEMP"];
    let mut env: Vec<(String, std::ffi::OsString)> = ENV_ALLOW
        .iter()
        .filter(|name| spec.tmp.is_none() || !temp.contains(name))
        .filter_map(|name| lookup(name).map(|value| ((*name).to_owned(), value)))
        .collect();
    if let Some(tmp) = &spec.tmp {
        for name in temp {
            env.push((name.to_owned(), tmp.clone().into_os_string()));
        }
    }
    env.push(("YAPPERS_BOT_NAME".to_owned(), spec.name.clone().into()));
    for (name, value) in &spec.env {
        env.push((name.clone(), value.into()));
    }
    env
}

/// The program and arguments that start `spec`: as is, or inside `bwrap` with an empty root
/// that holds only this bot's package, the SDKs, its own temporary folder and the runtimes.
/// The config folder (the key, the control socket) and the data folder with every other bot
/// are hidden behind `--tmpfs`; the package is bound back read-only.
pub fn command_line(spec: &Spec, sandbox: bool) -> (String, Vec<String>) {
    if !sandbox {
        return (spec.program.clone(), spec.args.clone());
    }
    let push_bind = |args: &mut Vec<String>, flag: &str, path: &std::path::Path| {
        if path.exists() {
            args.push(flag.to_owned());
            args.push(path.display().to_string());
            args.push(path.display().to_string());
        }
    };
    let mut args: Vec<String> = [
        "--die-with-parent",
        "--new-session",
        "--unshare-pid",
        "--unshare-ipc",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/var/tmp",
        "--tmpfs",
        "/dev/shm",
    ]
    .iter()
    .map(|a| (*a).to_owned())
    .collect();
    if let Some(config) = &spec.config_dir
        && config.exists()
    {
        args.push("--tmpfs".to_owned());
        args.push(config.display().to_string());
    }
    if let Some(bots) = &spec.bots_dir {
        if let Some(data) = bots.parent()
            && data.exists()
        {
            args.push("--tmpfs".to_owned());
            args.push(data.display().to_string());
        }
        for sdk in ["sdk-js", "sdk-py"] {
            push_bind(&mut args, "--ro-bind", &bots.join(sdk));
        }
    }
    push_bind(&mut args, "--ro-bind", &spec.dir);
    if let Some(tmp) = &spec.tmp {
        push_bind(&mut args, "--bind", tmp);
    }
    for runtime in [
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/etc/ld.so.cache",
        "/etc/ld.so.conf",
        "/etc/ld.so.conf.d",
        "/etc/resolv.conf",
        "/etc/hosts",
        "/etc/nsswitch.conf",
        "/etc/passwd",
        "/etc/group",
        "/etc/ssl",
        "/etc/ca-certificates",
    ] {
        push_bind(&mut args, "--ro-bind", std::path::Path::new(runtime));
    }
    args.push("--chdir".to_owned());
    args.push(spec.dir.display().to_string());
    args.push("--".to_owned());
    args.push(spec.program.clone());
    args.extend(spec.args.iter().cloned());
    ("bwrap".to_owned(), args)
}

/// C3a: kills one script by pid when a shutdown wait timed out and no uid helper covers it.
#[cfg(unix)]
pub fn force_kill(pid: u32) -> std::io::Result<()> {
    // SAFETY: `kill` only needs a valid pid and signal.
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) == 0 } {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub fn force_kill(pid: u32) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: the handle is checked before use and closed once.
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let killed = TerminateProcess(handle, 1);
        let error = (killed == 0).then(std::io::Error::last_os_error);
        let _ = CloseHandle(handle);
        match error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

#[cfg(not(any(unix, windows)))]
pub fn force_kill(_pid: u32) -> std::io::Result<()> {
    Ok(())
}

/// R7-2: every process of `run_as` is killed, including a script's double-forked children.
///
/// A forked child becomes the user, drops and verifies its capabilities,
/// and only then sends `SIGKILL`. Only
/// async-signal-safe calls run after the fork. The blocking `waitpid` runs off the tokio worker.
#[cfg(unix)]
pub fn kill_uid_processes(run_as: RunAs) -> Result<(), String> {
    // SAFETY: the uid getters have no preconditions.
    let server = unsafe { [libc::getuid(), libc::geteuid()] };
    if matches!(run_as.uid, 0 | u32::MAX) || server.contains(&run_as.uid) {
        return Err("refusing to clean up an invalid uid, root or the server's own user".into());
    }
    run_off_worker(move || kill_uid_processes_blocking(run_as))?
}

#[cfg(all(unix, not(target_os = "linux")))]
fn kill_uid_processes_blocking(run_as: RunAs) -> Result<(), String> {
    // SAFETY: the child makes only async-signal-safe libc calls and `_exit`s.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if pid == 0 {
        // SAFETY: see the function contract; no allocation or Rust runtime call after fork.
        unsafe {
            libc::alarm(10);
            if drop_privileges_and_verify(run_as).is_err() {
                libc::_exit(10);
            }
            loop {
                if libc::kill(-1, libc::SIGKILL) == 0 {
                    continue;
                }
                let error = errno();
                // No process of this user is left; EPERM means only other users' processes
                // remain, which this helper must never touch.
                if error == libc::ESRCH || error == libc::EPERM {
                    libc::_exit(0);
                }
                libc::_exit(11);
            }
        }
    }
    wait_uid_child(pid, "the script user's processes could not all be killed")
}

// Linux kill_something_info(-1) counts even EPERM targets and leaves the
// result at zero when all were denied. Its return value cannot tell us
// whether a bot process exists. Pin candidates before checking their UIDs.
#[cfg(target_os = "linux")]
fn live_bot_processes(uid: u32) -> std::io::Result<Vec<std::os::fd::OwnedFd>> {
    use std::io;
    use std::os::fd::{FromRawFd, OwnedFd};

    if std::fs::read_link("/proc/self")? != std::path::Path::new(&std::process::id().to_string()) {
        return Err(io::Error::other(
            "/proc belongs to a different PID namespace",
        ));
    }
    // An invisible bot would look like a free uid. Fail closed on restricted procfs.
    if std::fs::read_to_string("/proc/self/mountinfo")?
        .lines()
        .any(|line| {
            line.split_ascii_whitespace().nth(4) == Some("/proc") && line.contains("hidepid=")
        })
    {
        return Err(io::Error::other("bot cleanup needs /proc without hidepid"));
    }
    let mut targets = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if pid <= 1 {
            continue;
        }
        // SAFETY: pidfd_open takes a positive process id and zero flags.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0_u32) };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                continue;
            }
            return Err(error);
        }
        // SAFETY: the syscall returned a fresh descriptor owned by this scope.
        let handle = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        let status = match std::fs::read(entry.path().join("status")) {
            Ok(status) => status,
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => continue,
            Err(e) => return Err(e),
        };
        if !bot_uids_match(&status, uid)? {
            continue;
        }
        // A zombie is already dead, even if its parent never reaps it.
        let mut poll = libc::pollfd {
            fd: fd as i32,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll has one valid entry, held open by handle.
        if unsafe { libc::poll(&mut poll, 1, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if poll.revents & (libc::POLLIN | libc::POLLHUP) == 0 {
            targets.push(handle);
            if targets.len() == 64 {
                break;
            }
        }
    }
    Ok(targets)
}

#[cfg(target_os = "linux")]
fn bot_uids_match(status: &[u8], uid: u32) -> std::io::Result<bool> {
    // The process name need not be UTF-8. Only parse the kernel's Uid line.
    let invalid = || std::io::Error::other("cannot determine the process owner");
    let field = status
        .split(|b| *b == b'\n')
        .find_map(|line| line.strip_prefix(b"Uid:"))
        .ok_or_else(invalid)?;
    let mut ids = std::str::from_utf8(field)
        .map_err(|_| invalid())?
        .split_ascii_whitespace();
    for _ in 0..4 {
        let id = ids.next().and_then(|id| id.parse::<u32>().ok());
        if id.ok_or_else(invalid)? != uid {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(target_os = "linux")]
fn kill_uid_processes_blocking(run_as: RunAs) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let targets = live_bot_processes(run_as.uid)
            .map_err(|e| format!("cannot inspect the script user's processes: {e}"))?;
        if targets.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("the script user still has live processes after 10 seconds".into());
        }
        // SAFETY: no allocation or locks in the child. Only the child signals,
        // with no capabilities and the kernel checking permissions again.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if pid == 0 {
            // SAFETY: the inherited pidfds stay open until _exit.
            unsafe {
                libc::alarm(10);
                if drop_privileges_and_verify(run_as).is_err() {
                    libc::_exit(10);
                }
                for target in &targets {
                    if libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        target.as_raw_fd(),
                        libc::SIGKILL,
                        std::ptr::null::<libc::siginfo_t>(),
                        0_u32,
                    ) != 0
                        && errno() != libc::ESRCH
                    {
                        libc::_exit(11);
                    }
                }
                libc::_exit(0);
            }
        }
        wait_uid_child(pid, "the script user's processes could not all be killed")?;
        // Catch descendants forked during the scan, without spinning on exiting tasks.
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// R7-2/R7-5: removes `/dev/shm`, `/tmp` and `/var/tmp` entries owned by `run_as` on delete,
/// never following a symlink. Directories are removed recursively by the same forked helper.
#[cfg(unix)]
pub fn remove_uid_temp_files(run_as: RunAs, dirs: &[&std::path::Path]) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let mut paths: Vec<std::ffi::CString> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            if meta.uid() != run_as.uid {
                continue;
            }
            if let Ok(path) = std::ffi::CString::new(entry.path().as_os_str().as_bytes()) {
                paths.push(path);
            }
        }
    }
    if paths.is_empty() {
        return Ok(());
    }
    run_off_worker(move || remove_uid_paths_blocking(run_as, paths))?
}

#[cfg(all(unix, not(target_os = "linux")))]
fn remove_uid_paths_blocking(run_as: RunAs, paths: Vec<std::ffi::CString>) -> Result<(), String> {
    // Non-Linux Unix has no recursive openat walk here: remove the entries themselves (a
    // directory only if it is already empty). The threaded callers still get a uid child.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if pid == 0 {
        // SAFETY: only unlink/rmdir on strings allocated before the fork.
        unsafe {
            libc::alarm(10);
            if drop_privileges_and_verify(run_as).is_err() {
                libc::_exit(10);
            }
            for path in &paths {
                if libc::unlink(path.as_ptr()) != 0 && libc::rmdir(path.as_ptr()) != 0 {
                    libc::_exit(11);
                }
            }
            libc::_exit(0);
        }
    }
    wait_uid_child(
        pid,
        "the script user's temporary files could not all be removed",
    )
}

#[cfg(target_os = "linux")]
fn remove_uid_paths_blocking(run_as: RunAs, paths: Vec<std::ffi::CString>) -> Result<(), String> {
    // C1: the names are unpredictable for this run, and the seed is drawn before the fork.
    let seed = tree_clear_seed()?;
    // SAFETY: the child only calls libc/openat/unlinkat on strings allocated before the fork.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if pid == 0 {
        // SAFETY: see above; paths outlive the child's copy-on-write view.
        unsafe {
            // B1: a watchdog reset after every removal instead of a fixed cap on the whole run.
            libc::alarm(TREE_STALL_SECS);
            if drop_privileges_and_verify(run_as).is_err() {
                libc::_exit(10);
            }
            for path in &paths {
                if !remove_path_at(libc::AT_FDCWD, path.as_ptr(), seed) {
                    libc::_exit(11);
                }
                libc::alarm(TREE_STALL_SECS);
            }
            libc::_exit(0);
        }
    }
    wait_uid_child(
        pid,
        "the script user's temporary files could not all be removed",
    )
}

/// R7-5/N2: clears `path`'s contents as the bot's uid, recursively and without following a
/// symlink. The folder itself stays for the server to remove or reuse.
#[cfg(target_os = "linux")]
pub fn clear_uid_tree(run_as: RunAs, path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| "the temporary folder path holds a NUL".to_owned())?;
    run_off_worker(move || {
        // C1: the names are unpredictable for this run, and the seed is drawn before the fork.
        let seed = tree_clear_seed()?;
        // SAFETY: the child only calls libc/openat/unlinkat on a string allocated before fork.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if pid == 0 {
            // SAFETY: see above.
            unsafe {
                // B1: `clear_tree_fd` pushes this deadline back on every removal.
                libc::alarm(TREE_STALL_SECS);
                if drop_privileges_and_verify(run_as).is_err() {
                    libc::_exit(10);
                }
                libc::_exit(if clear_path_at(libc::AT_FDCWD, path.as_ptr(), seed) {
                    0
                } else {
                    11
                });
            }
        }
        wait_uid_child(pid, "the script's temporary files could not all be removed")
    })?
}

#[cfg(unix)]
fn wait_uid_child(pid: libc::pid_t, message: &str) -> Result<(), String> {
    let mut status = 0;
    // SAFETY: `pid` is this helper's child and `status` is a valid out pointer.
    let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
    if waited < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
        Ok(())
    } else {
        Err(format!("{message} (status {status})"))
    }
}

/// Runs a blocking job on the tokio blocking pool when there is one; the fork, capability
/// drop, unlinkat walk and `waitpid` never run on a tokio worker.
#[cfg(unix)]
fn run_off_worker<T, F>(job: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current()
        && handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
    {
        return tokio::task::block_in_place(|| handle.block_on(tokio::task::spawn_blocking(job)))
            .map_err(|error| error.to_string());
    }
    std::thread::spawn(job)
        .join()
        .map_err(|_| "the script-user helper thread panicked".to_owned())
}

#[cfg(all(test, target_os = "linux"))]
static FAIL_PRIVILEGE_DROP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Test seam: makes the forked helper fail its privilege drop before it can signal anything.
#[cfg(all(test, target_os = "linux"))]
pub fn fail_privilege_drop_for_test(fail: bool) {
    FAIL_PRIVILEGE_DROP.store(fail, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct CapHeader {
    version: u32,
    pid: i32,
}

#[cfg(target_os = "linux")]
#[repr(C)]
#[derive(Clone, Copy)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

#[cfg(target_os = "linux")]
const CAP_VERSION_3: u32 = 0x2008_0522;

#[cfg(target_os = "linux")]
fn capability_sets_are_empty(data: &[CapData; 2]) -> bool {
    data.iter()
        .all(|set| set.effective == 0 && set.permitted == 0 && set.inheritable == 0)
}

/// N1: becomes `run_as`, drops every capability, and refuses to return unless both the
/// effective and permitted sets are empty and all real/effective ids are the target's.
#[cfg(target_os = "linux")]
unsafe fn drop_privileges_and_verify(run_as: RunAs) -> Result<(), i32> {
    #[cfg(test)]
    if FAIL_PRIVILEGE_DROP.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(90);
    }
    // SAFETY: the caller forked a helper that is the only thread in its process; the ids were
    // resolved by the server and every pointer below is valid for the call.
    unsafe {
        if libc::setgroups(0, std::ptr::null()) != 0 {
            return Err(10);
        }
        if libc::setgid(run_as.gid) != 0
            || libc::getgid() != run_as.gid
            || libc::getegid() != run_as.gid
        {
            return Err(11);
        }
        if libc::setuid(run_as.uid) != 0
            || libc::getuid() != run_as.uid
            || libc::geteuid() != run_as.uid
        {
            return Err(12);
        }
        if libc::prctl(
            libc::PR_CAP_AMBIENT,
            libc::PR_CAP_AMBIENT_CLEAR_ALL,
            0,
            0,
            0,
        ) != 0
            && errno() != libc::EINVAL
        {
            return Err(13);
        }
        let mut header = CapHeader {
            version: CAP_VERSION_3,
            pid: 0,
        };
        let empty = [CapData {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        }; 2];
        if libc::syscall(
            libc::SYS_capset,
            std::ptr::from_mut(&mut header),
            empty.as_ptr(),
        ) != 0
        {
            return Err(14);
        }
        let mut read = [CapData {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        }; 2];
        let mut header = CapHeader {
            version: CAP_VERSION_3,
            pid: 0,
        };
        if libc::syscall(
            libc::SYS_capget,
            std::ptr::from_mut(&mut header),
            read.as_mut_ptr(),
        ) != 0
        {
            return Err(15);
        }
        if !capability_sets_are_empty(&read) {
            return Err(16);
        }
        Ok(())
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
unsafe fn drop_privileges_and_verify(run_as: RunAs) -> Result<(), i32> {
    // SAFETY: the caller forked a helper that is the only thread in its process; the ids were
    // resolved by the server.
    unsafe {
        if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(run_as.gid) != 0 {
            return Err(10);
        }
        if libc::setuid(run_as.uid) != 0
            || libc::getuid() != run_as.uid
            || libc::geteuid() != run_as.uid
        {
            return Err(11);
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct LinuxDirent64 {
    d_ino: u64,
    d_off: i64,
    d_reclen: u16,
    d_type: u8,
    d_name: [libc::c_char; 1],
}

/// A large tree keeps making progress; only a walk that removes nothing for this long fails.
#[cfg(target_os = "linux")]
const TREE_STALL_SECS: libc::c_uint = 10;

#[cfg(target_os = "linux")]
unsafe fn monotonic_ms() -> u64 {
    // SAFETY: `time` is a valid out pointer and the clock has no preconditions.
    unsafe {
        let mut time: libc::timespec = std::mem::zeroed();
        if libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) != 0 {
            return 0;
        }
        u64::try_from(time.tv_sec)
            .unwrap_or(0)
            .saturating_mul(1_000)
            .saturating_add(u64::try_from(time.tv_nsec / 1_000_000).unwrap_or(0))
    }
}

/// C1: the per-run part of every flattened entry name, drawn before the fork.
#[cfg(target_os = "linux")]
fn tree_clear_seed() -> Result<u64, String> {
    let mut bytes = [0_u8; 8];
    let mut filled = 0_usize;
    while filled < bytes.len() {
        // SAFETY: the buffer and its remaining length are valid.
        let count = unsafe {
            libc::syscall(
                libc::SYS_getrandom,
                bytes[filled..].as_mut_ptr(),
                bytes.len() - filled,
                0_u32,
            )
        };
        if count < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!(
                "cannot name the temporary folder's entries: {error}"
            ));
        }
        filled = filled.saturating_add(usize::try_from(count).unwrap_or(0));
    }
    Ok(u64::from_ne_bytes(bytes))
}

/// B1: resets the forked helper's stall alarm at most once a second while entries go.
#[cfg(target_os = "linux")]
unsafe fn note_tree_progress(last_alarm_ms: &mut u64) {
    // SAFETY: the forked helper is the only thread in its process; the alarm only needs this
    // process.
    unsafe {
        let now = monotonic_ms();
        if now.saturating_sub(*last_alarm_ms) >= 1_000 {
            *last_alarm_ms = now;
            libc::alarm(TREE_STALL_SECS);
        }
    }
}

#[cfg(target_os = "linux")]
unsafe fn directory_entries(fd: libc::c_int, buffer: &mut [u64; 1024]) -> isize {
    // SAFETY: `fd` is an open directory and `buffer` is a valid writable buffer of its size.
    unsafe {
        libc::syscall(
            libc::SYS_getdents64,
            fd,
            buffer.as_mut_ptr().cast::<u8>(),
            std::mem::size_of_val(buffer),
        ) as isize
    }
}

#[cfg(target_os = "linux")]
unsafe fn dot_entry(name: *const libc::c_char) -> bool {
    // SAFETY: `name` points at a NUL-terminated entry name from `getdents64`.
    unsafe {
        *name == b'.' as libc::c_char
            && (*name.add(1) == 0 || (*name.add(1) == b'.' as libc::c_char && *name.add(2) == 0))
    }
}

/// B1/C1: writes `.yappers-clear-<seeded hex>-<counter>` into `scratch` (64 bytes).
#[cfg(target_os = "linux")]
unsafe fn write_move_name(scratch: *mut libc::c_char, seed: u64, counter: u64) {
    // SAFETY: the caller passes a writable 64-byte buffer, enough for the fixed name.
    unsafe {
        const PREFIX: &[u8] = b".yappers-clear-";
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut at = 0_usize;
        for byte in PREFIX {
            *scratch.add(at) = *byte as libc::c_char;
            at += 1;
        }
        for byte in seed.to_be_bytes() {
            *scratch.add(at) = HEX[usize::from(byte >> 4)] as libc::c_char;
            *scratch.add(at + 1) = HEX[usize::from(byte & 0x0f)] as libc::c_char;
            at += 2;
        }
        *scratch.add(at) = b'-' as libc::c_char;
        at += 1;
        let mut value = counter;
        let mut digits = [0_u8; 20];
        let mut count = 0_usize;
        loop {
            digits[count] = b'0' + (value % 10) as u8;
            value /= 10;
            count += 1;
            if value == 0 {
                break;
            }
        }
        for index in (0..count).rev() {
            *scratch.add(at) = digits[index] as libc::c_char;
            at += 1;
        }
        *scratch.add(at) = 0;
    }
}

#[cfg(target_os = "linux")]
enum RenameOutcome {
    Done,
    Collision,
    Failed,
}

/// C1: renames without replacing anything, with a pre-checked `renameat` only on kernels that
/// do not know `renameat2`.
#[cfg(target_os = "linux")]
unsafe fn rename_entry(
    source: libc::c_int,
    name: *const libc::c_char,
    destination: libc::c_int,
    target: *const libc::c_char,
) -> RenameOutcome {
    // SAFETY: both descriptors are open directories and both names are NUL-terminated strings
    // that outlive the call.
    unsafe {
        if libc::syscall(
            libc::SYS_renameat2,
            source,
            name,
            destination,
            target,
            libc::RENAME_NOREPLACE as libc::c_uint,
        ) == 0
        {
            return RenameOutcome::Done;
        }
        match errno() {
            libc::EEXIST => RenameOutcome::Collision,
            libc::ENOSYS | libc::EINVAL => {
                rename_entry_with_precheck(source, name, destination, target)
            }
            _ => RenameOutcome::Failed,
        }
    }
}

#[cfg(target_os = "linux")]
unsafe fn rename_entry_with_precheck(
    source: libc::c_int,
    name: *const libc::c_char,
    destination: libc::c_int,
    target: *const libc::c_char,
) -> RenameOutcome {
    // SAFETY: both descriptors are open directories, both names are NUL-terminated, and `stat`
    // is a valid out pointer.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        if libc::fstatat(destination, target, &mut stat, libc::AT_SYMLINK_NOFOLLOW) == 0 {
            return RenameOutcome::Collision;
        }
        if errno() != libc::ENOENT {
            return RenameOutcome::Failed;
        }
        if libc::renameat(source, name, destination, target) == 0 {
            return RenameOutcome::Done;
        }
        match errno() {
            libc::EEXIST | libc::ENOTEMPTY | libc::EISDIR | libc::ENOTDIR => {
                RenameOutcome::Collision
            }
            _ => RenameOutcome::Failed,
        }
    }
}

/// Moves `name` under `destination` as a unique hidden entry, so a deep subtree is flattened
/// into the root one level at a time instead of keeping one file descriptor per depth. The
/// name carries a per-run random seed and skips the folder currently being emptied.
#[cfg(target_os = "linux")]
unsafe fn move_entry_unique(
    source: libc::c_int,
    name: *const libc::c_char,
    destination: libc::c_int,
    seed: u64,
    counter: &mut u64,
    avoid: *const libc::c_char,
    scratch: *mut libc::c_char,
) -> bool {
    // SAFETY: both descriptors are open directories, the names are NUL-terminated, and
    // `scratch` is a writable 64-byte buffer.
    unsafe {
        for _ in 0..1_024 {
            let value = *counter;
            *counter = counter.saturating_add(1);
            write_move_name(scratch, seed, value);
            if !avoid.is_null() && libc::strcmp(scratch, avoid) == 0 {
                continue;
            }
            match rename_entry(source, name, destination, scratch) {
                RenameOutcome::Done => return true,
                RenameOutcome::Collision => continue,
                RenameOutcome::Failed => return false,
            }
        }
        false
    }
}

/// B1: empties `fd` iteratively. Non-empty subdirectories are moved entry by entry into the
/// root and processed there; one child descriptor at a time suffices at any depth. Callers in
/// the forked helper arm a stall alarm, which this resets after every removal.
#[cfg(target_os = "linux")]
unsafe fn clear_tree_fd(fd: libc::c_int, seed: u64) -> bool {
    // SAFETY: `fd` is an open directory; every entry pointer comes from a `getdents64` buffer
    // that is still alive, and the names it yields are NUL-terminated within that record.
    unsafe {
        let mut entries = [0_u64; 1024];
        let mut child_entries = [0_u64; 1024];
        let mut scratch = [0 as libc::c_char; 64];
        let mut counter = 0_u64;
        let mut last_alarm_ms = monotonic_ms();
        loop {
            if libc::lseek(fd, 0, libc::SEEK_SET) < 0 {
                return false;
            }
            let mut removed = false;
            let mut restart = false;
            loop {
                let count = directory_entries(fd, &mut entries);
                if count < 0 {
                    return false;
                }
                if count == 0 {
                    break;
                }
                let base = entries.as_ptr().cast::<u8>();
                let mut offset = 0_usize;
                while offset < count as usize {
                    let entry = base.add(offset) as *const LinuxDirent64;
                    let length = (*entry).d_reclen as usize;
                    if length == 0 || offset + length > count as usize {
                        return false;
                    }
                    let name = (*entry).d_name.as_ptr();
                    offset += length;
                    if dot_entry(name) {
                        continue;
                    }
                    if libc::unlinkat(fd, name, 0) == 0
                        || libc::unlinkat(fd, name, libc::AT_REMOVEDIR) == 0
                    {
                        removed = true;
                        note_tree_progress(&mut last_alarm_ms);
                        continue;
                    }
                    let child = libc::openat(
                        fd,
                        name,
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    );
                    if child < 0 {
                        return false;
                    }
                    loop {
                        if libc::lseek(child, 0, libc::SEEK_SET) < 0 {
                            libc::close(child);
                            return false;
                        }
                        let child_count = directory_entries(child, &mut child_entries);
                        if child_count < 0 {
                            libc::close(child);
                            return false;
                        }
                        if child_count == 0 {
                            break;
                        }
                        let child_base = child_entries.as_ptr().cast::<u8>();
                        let mut child_offset = 0_usize;
                        while child_offset < child_count as usize {
                            let entry = child_base.add(child_offset) as *const LinuxDirent64;
                            let length = (*entry).d_reclen as usize;
                            if length == 0 || child_offset + length > child_count as usize {
                                libc::close(child);
                                return false;
                            }
                            let child_name = (*entry).d_name.as_ptr();
                            child_offset += length;
                            if dot_entry(child_name) {
                                continue;
                            }
                            if !move_entry_unique(
                                child,
                                child_name,
                                fd,
                                seed,
                                &mut counter,
                                name,
                                scratch.as_mut_ptr(),
                            ) {
                                libc::close(child);
                                return false;
                            }
                            note_tree_progress(&mut last_alarm_ms);
                        }
                    }
                    libc::close(child);
                    if libc::unlinkat(fd, name, libc::AT_REMOVEDIR) != 0 {
                        return false;
                    }
                    removed = true;
                    note_tree_progress(&mut last_alarm_ms);
                    // Root offsets moved: start its scan again.
                    restart = true;
                    break;
                }
                if restart {
                    break;
                }
            }
            if !removed {
                return true;
            }
        }
    }
}

/// Opens `name` under `parent` as a directory without following a symlink; a file or symlink
/// is unlinked, a real directory is emptied iteratively and then removed.
#[cfg(target_os = "linux")]
unsafe fn remove_path_at(parent: libc::c_int, name: *const libc::c_char, seed: u64) -> bool {
    // SAFETY: `parent` is an open directory and `name` is a NUL-terminated string.
    unsafe {
        let fd = libc::openat(
            parent,
            name,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        );
        if fd < 0 {
            return libc::unlinkat(parent, name, 0) == 0;
        }
        let cleared = clear_tree_fd(fd, seed);
        libc::close(fd);
        cleared && libc::unlinkat(parent, name, libc::AT_REMOVEDIR) == 0
    }
}

/// Empties the directory `name` under `parent`, keeping the directory itself.
#[cfg(target_os = "linux")]
unsafe fn clear_path_at(parent: libc::c_int, name: *const libc::c_char, seed: u64) -> bool {
    // SAFETY: `parent` is an open directory and `name` is a NUL-terminated string.
    unsafe {
        let fd = libc::openat(
            parent,
            name,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        );
        if fd < 0 {
            return false;
        }
        let cleared = clear_tree_fd(fd, seed);
        libc::close(fd);
        cleared
    }
}

fn start(spec: &Spec, limits: &Limits) -> std::io::Result<Child> {
    let run_as = limits.run_as;
    let (program, args) = command_line(spec, limits.sandbox);
    let mut command = Command::new(program);
    command
        .args(&args)
        .current_dir(&spec.dir)
        .env_clear()
        .envs(script_env(spec, |name| std::env::var_os(name)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    if let Some(run_as) = run_as {
        command.uid(run_as.uid).gid(run_as.gid);
        // SAFETY: runs in the forked child before exec and calls only prctl, which is
        // async-signal-safe. Clearing the ambient capabilities (the server may hold
        // CAP_SETUID/CAP_SETGID to switch users) means the script starts with none.
        #[cfg(target_os = "linux")]
        unsafe {
            command.pre_exec(|| {
                if libc::prctl(
                    libc::PR_CAP_AMBIENT,
                    libc::PR_CAP_AMBIENT_CLEAR_ALL,
                    0,
                    0,
                    0,
                ) != 0
                {
                    let error = std::io::Error::last_os_error();
                    // A kernel without ambient capabilities has none to clear.
                    if error.raw_os_error() != Some(libc::EINVAL) {
                        return Err(error);
                    }
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = run_as;
    command.spawn()
}

/// Keeps a script's stderr in its log: lines cut at [`STDERR_LINE_BYTES`], at most
/// [`STDERR_LINES_PER_SECOND`] a second (the rest counted), with no limit on the total.
async fn log_stderr(stderr: impl tokio::io::AsyncRead + Unpin, host: Arc<dyn Host>) {
    let mut reader = BufReader::with_capacity(16 * 1024, stderr);
    let mut line = Vec::new();
    let mut window = Instant::now();
    let mut kept = 0_u32;
    let mut dropped = 0_u64;
    let mut emit = |line: &[u8], host: &Arc<dyn Host>| {
        if window.elapsed() >= Duration::from_secs(1) {
            if dropped > 0 {
                host.log(&format!(
                    "[host] {dropped} script log lines dropped (over {STDERR_LINES_PER_SECOND} a second)"
                ));
            }
            window = Instant::now();
            kept = 0;
            dropped = 0;
        }
        if kept < STDERR_LINES_PER_SECOND {
            kept += 1;
            host.log(&format!("[script] {}", String::from_utf8_lossy(line)));
        } else {
            dropped += 1;
        }
    };
    loop {
        let chunk = match reader.fill_buf().await {
            Ok([]) | Err(_) => break,
            Ok(chunk) => chunk,
        };
        let taken = chunk.len();
        let mut rest = chunk;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            let room = STDERR_LINE_BYTES.saturating_sub(line.len());
            line.extend_from_slice(&rest[..end.min(room)]);
            emit(&line, &host);
            line.clear();
            rest = &rest[end + 1..];
        }
        let room = STDERR_LINE_BYTES.saturating_sub(line.len());
        line.extend_from_slice(&rest[..rest.len().min(room)]);
        reader.consume(taken);
    }
    if !line.is_empty() {
        emit(&line, &host);
    }
}

enum Ended {
    Stopped,
    Failed(String),
}

/// How long a killed script may take to exit before the kill counts as failed.
const KILL_WAIT: Duration = Duration::from_secs(5);

/// C3a: a script that stops reading its stdin must not hold the host forever.
const STDIN_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

enum StdinWrite {
    Written,
    Stopped,
    TimedOut,
    Closed,
}

/// C3a: writes one protocol line, bounded by [`STDIN_WRITE_TIMEOUT`] and by a stop request.
async fn write_message(
    stdin: &mut tokio::process::ChildStdin,
    bytes: &[u8],
    stopped: &watch::Receiver<bool>,
) -> StdinWrite {
    let mut stopped = stopped.clone();
    if *stopped.borrow() {
        return StdinWrite::Stopped;
    }
    tokio::select! {
        _ = stopped.changed() => StdinWrite::Stopped,
        result = tokio::time::timeout(STDIN_WRITE_TIMEOUT, stdin.write_all(bytes)) => {
            match result {
                Ok(Ok(())) => StdinWrite::Written,
                Ok(Err(_)) => StdinWrite::Closed,
                Err(_) => StdinWrite::TimedOut,
            }
        }
    }
}

fn write_end(result: StdinWrite) -> Option<Ended> {
    match result {
        StdinWrite::Written => None,
        StdinWrite::Stopped => Some(Ended::Stopped),
        StdinWrite::TimedOut => Some(Ended::Failed("stdin write timed out".into())),
        StdinWrite::Closed => Some(Ended::Failed("stdin closed".into())),
    }
}

/// Kills `child` unless it exited, and makes sure it is gone: a kill the system refused (the
/// server lacking CAP_KILL for a script running as another user) or a process still there
/// after [`KILL_WAIT`] is logged and counted, never ignored.
async fn stop_child(mut child: Child, host: &Arc<dyn Host>) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let pid = child.id().unwrap_or(0);
    if let Err(error) = child.start_kill() {
        tracing::error!(pid, %error, "a bot script could not be stopped");
        host.stop_failed(&format!(
            "[host] could not stop the script (pid {pid}): {error}"
        ));
        return;
    }
    match tokio::time::timeout(KILL_WAIT, child.wait()).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => host.stop_failed(&format!(
            "[host] could not confirm the script stopped (pid {pid}): {error}"
        )),
        Err(_) => host.stop_failed(&format!(
            "[host] the script (pid {pid}) is still running after being stopped"
        )),
    }
}

/// One run of the child, until it exits, misbehaves or the bot is stopped; the caller stops
/// the child after ([`stop_child`]).
async fn run(
    spec: &Spec,
    limits: &Limits,
    host: &Arc<dyn Host>,
    child: &mut Child,
    queue: &mut mpsc::Receiver<Value>,
    stopped: &mut watch::Receiver<bool>,
) -> Ended {
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Ended::Failed("no stdio".into());
    };
    // The script's stderr is its log: kept in the bot's sealed log ring, never the server's.
    tokio::spawn(log_stderr(stderr, Arc::clone(host)));
    // Lines the bot sent, read with the line bound and the flood meter.
    let (lines_tx, mut lines) = mpsc::channel::<Result<Vec<u8>, String>>(64);
    let reader_limits = limits.clone();
    let reader_name = spec.name.clone();
    let reader = tokio::spawn(read_lines(stdout, reader_limits, reader_name, lines_tx));
    let _reader = AbortOnDrop(reader);

    let stop_watch = stopped.clone();
    if *stop_watch.borrow() {
        return Ended::Stopped;
    }
    let hello = {
        let mut waiter = stop_watch.clone();
        if *waiter.borrow() {
            return Ended::Stopped;
        }
        tokio::select! {
            _ = waiter.changed() => return Ended::Stopped,
            hello = host.hello(&spec.name) => hello,
        }
    };
    if let Some(end) =
        write_end(write_message(&mut stdin, &protocol::encode(&hello), &stop_watch).await)
    {
        return end;
    }
    let ended = serve(
        spec, limits, host, child, &mut stdin, &mut lines, queue, stopped,
    )
    .await;
    if matches!(ended, Ended::Stopped) {
        drain(spec, limits, host, child, &mut stdin, &mut lines).await;
    }
    ended
}

/// Lines the bot sent, each read with the line bound (or why its output ended).
type Lines = mpsc::Receiver<Result<Vec<u8>, String>>;

/// The running script after its hello: events, pings and requests, until it ends or is
/// stopped.
#[allow(clippy::too_many_arguments)]
async fn serve(
    spec: &Spec,
    limits: &Limits,
    host: &Arc<dyn Host>,
    child: &mut Child,
    stdin: &mut tokio::process::ChildStdin,
    lines: &mut Lines,
    queue: &mut mpsc::Receiver<Value>,
    stopped: &mut watch::Receiver<bool>,
) -> Ended {
    let stop_watch = stopped.clone();
    let mut bucket = TokenBucket::new(limits.rate, Instant::now());
    let mut ping = tokio::time::interval(limits.ping_interval);
    ping.tick().await;
    let mut awaiting_pong: Option<u64> = None;
    let mut ping_counter = 0_u64;
    loop {
        if *stopped.borrow() {
            return Ended::Stopped;
        }
        tokio::select! {
            _ = stopped.changed() => return Ended::Stopped,
            status = child.wait() => {
                return Ended::Failed(format!("exited: {}", status.map_or_else(|e| e.to_string(), |s| s.to_string())));
            }
            _ = ping.tick() => {
                if awaiting_pong.is_some() {
                    return Ended::Failed("no pong within the ping interval".into());
                }
                ping_counter += 1;
                awaiting_pong = Some(ping_counter);
                if let Some(end) = write_end(
                    write_message(
                        stdin,
                        &protocol::encode(&protocol::ping(ping_counter)),
                        &stop_watch,
                    )
                    .await,
                ) {
                    return end;
                }
            }
            event = queue.recv() => {
                let Some(event) = event else { return Ended::Stopped };
                if let Some(end) = write_end(
                    write_message(stdin, &protocol::encode(&event), &stop_watch).await,
                ) {
                    return end;
                }
            }
            line = lines.recv() => {
                let line = match line {
                    Some(Ok(line)) => line,
                    Some(Err(reason)) => return Ended::Failed(reason),
                    None => return Ended::Failed("closed its output".into()),
                };
                let reply = match protocol::decode(&line) {
                    Ok(Incoming::Pong { t }) => {
                        if awaiting_pong == Some(t) {
                            awaiting_pong = None;
                        }
                        continue;
                    }
                    Ok(Incoming::Ignored) => continue,
                    Err(reason) => {
                        tracing::debug!(bot = %spec.name, %reason, "dropped a line");
                        continue;
                    }
                    Ok(Incoming::Request { id, kind, body }) => {
                        let mut waiter = stop_watch.clone();
                        if *waiter.borrow() {
                            return Ended::Stopped;
                        }
                        let cancelled = async move {
                            let _ = waiter.changed().await;
                        };
                        match answer(spec, host, &mut bucket, &id, &kind, body, cancelled).await {
                            Some(reply) => reply,
                            None => return Ended::Stopped,
                        }
                    }
                };
                if let Some(end) = write_end(
                    write_message(stdin, &protocol::encode(&reply), &stop_watch).await,
                ) {
                    return end;
                }
            }
        }
    }
}

/// Answers one request (rate-limited, bounded by [`REQUEST_DEADLINE`]); `None` when
/// `cancelled` finished first.
async fn answer(
    spec: &Spec,
    host: &Arc<dyn Host>,
    bucket: &mut TokenBucket,
    id: &str,
    kind: &str,
    body: Value,
    cancelled: impl std::future::Future<Output = ()>,
) -> Option<Value> {
    if !bucket.take(Instant::now()) {
        return Some(protocol::error(
            id,
            &Refusal::new(ErrorCode::RateLimited, "over 50 commands a second"),
        ));
    }
    let handled = tokio::select! {
        () = cancelled => return None,
        result = tokio::time::timeout(REQUEST_DEADLINE, host.handle(&spec.name, kind, body)) => result,
    };
    Some(match handled {
        Ok(Ok(result)) => protocol::ok(id, result),
        Ok(Err(refusal)) => protocol::error(id, &refusal),
        Err(_) => protocol::error(
            id,
            &Refusal::new(ErrorCode::TimedOut, "the request took too long"),
        ),
    })
}

/// A stopped script's last moments: it gets a `stop` event and, until it exits or
/// [`Limits::stop_grace`] passes, its requests are still answered (a goodbye, a last write).
/// The caller kills it after.
async fn drain(
    spec: &Spec,
    limits: &Limits,
    host: &Arc<dyn Host>,
    child: &mut Child,
    stdin: &mut tokio::process::ChildStdin,
    lines: &mut Lines,
) {
    if limits.stop_grace.is_zero() || matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let deadline = tokio::time::Instant::now() + limits.stop_grace;
    // The stop was seen already; these writes are bounded by the deadline instead.
    let (_open, never) = watch::channel(false);
    let grace_ms = u64::try_from(limits.stop_grace.as_millis()).unwrap_or(u64::MAX);
    let stop = protocol::event("stop", serde_json::json!({"grace_ms": grace_ms}));
    let wrote = tokio::time::timeout_at(
        deadline,
        write_message(stdin, &protocol::encode(&stop), &never),
    )
    .await;
    if !matches!(wrote, Ok(StdinWrite::Written)) {
        return;
    }
    let mut bucket = TokenBucket::new(limits.rate, Instant::now());
    loop {
        tokio::select! {
            _ = child.wait() => return,
            () = tokio::time::sleep_until(deadline) => {
                host.log("[host] the script did not stop within its grace; stopping it");
                return;
            }
            line = lines.recv() => {
                let Some(Ok(line)) = line else { return };
                let Ok(Incoming::Request { id, kind, body }) = protocol::decode(&line) else {
                    continue;
                };
                let cancelled = tokio::time::sleep_until(deadline);
                let Some(reply) =
                    answer(spec, host, &mut bucket, &id, &kind, body, cancelled).await
                else {
                    return;
                };
                let wrote = tokio::time::timeout_at(
                    deadline,
                    write_message(stdin, &protocol::encode(&reply), &never),
                )
                .await;
                if !matches!(wrote, Ok(StdinWrite::Written)) {
                    return;
                }
            }
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Splits the bot's stdout into lines of at most `max_line` bytes (longer ones are dropped
/// whole), and reports a flood as an error line, after which it stops.
async fn read_lines(
    stdout: tokio::process::ChildStdout,
    limits: Limits,
    name: String,
    sink: mpsc::Sender<Result<Vec<u8>, String>>,
) {
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut meter = FloodMeter::new(limits.flood_bytes, limits.flood_seconds, Instant::now());
    let mut line = Vec::new();
    let mut overlong = false;
    loop {
        let chunk = match reader.fill_buf().await {
            Ok([]) | Err(_) => return,
            Ok(chunk) => chunk,
        };
        let taken = chunk.len();
        if meter.record(taken, Instant::now()) {
            let _ = sink.send(Err("flooded its output".into())).await;
            return;
        }
        let mut rest = chunk;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            if !overlong && line.len() + end <= limits.max_line {
                line.extend_from_slice(&rest[..end]);
                if sink.send(Ok(std::mem::take(&mut line))).await.is_err() {
                    return;
                }
            } else {
                tracing::warn!(bot = %name, "dropped a line over {} bytes", limits.max_line);
            }
            line.clear();
            overlong = false;
            rest = &rest[end + 1..];
        }
        if !overlong {
            if line.len() + rest.len() > limits.max_line {
                overlong = true;
                line.clear();
            } else {
                line.extend_from_slice(rest);
            }
        }
        reader.consume(taken);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    const MODE: &str = "YAPPERS_FAKE_BOT_MODE";

    /// The fake bot: this test binary re-run with [`MODE`] set runs one of these and exits.
    #[test]
    fn fake_bot() {
        let Ok(mode) = std::env::var(MODE) else {
            return;
        };
        use std::io::{BufRead, Write};
        let mut out = std::io::stdout();
        // The harness has printed `test ... ` without a newline: end that line first.
        out.write_all(b"\n").unwrap();
        let mut say = |value: Value| {
            let mut line = serde_json::to_vec(&value).unwrap();
            line.push(b'\n');
            out.write_all(&line).unwrap();
            out.flush().unwrap();
        };
        let stdin = std::io::stdin();
        let mut lines = stdin.lock().lines();
        let _hello = lines.next();
        match mode.as_str() {
            "crash" => std::process::exit(3),
            "flood" => loop {
                say(json!({"v":1,"type":"noise","pad":"x".repeat(4096)}));
            },
            "silent" => loop {
                // Never answers a ping.
                if lines.next().is_none() {
                    std::process::exit(0);
                }
            },
            "blocked" => loop {
                // C3a: never reads stdin, so a full pipe stalls a host write.
                std::thread::sleep(std::time::Duration::from_secs(1));
            },
            "lifecycle" => {
                // Keeps every event in the bot's kv store (`e0001`, ...), answers each tick
                // (an error for a job named `fail*`), and exits once its stop note is stored.
                let mut n = 0;
                let mut stop_note = None;
                for line in lines.by_ref() {
                    let Ok(line) = line else { break };
                    let value: Value = serde_json::from_str(&line).unwrap_or_default();
                    if value["type"] == "ping" {
                        say(json!({"v":1,"type":"pong","t":value["t"]}));
                    }
                    if value["type"] == "reply" && Some(&value["id"]) == stop_note.as_ref() {
                        std::process::exit(0);
                    }
                    if value["type"] != "event" {
                        continue;
                    }
                    n += 1;
                    let id = json!(format!("kv{n}"));
                    say(
                        json!({"v":1,"type":"kv_set","id":id,"key":format!("e{n:04}"),
                        "value":value}),
                    );
                    if value["event"] == "stop" {
                        stop_note = Some(id);
                    }
                    if value["event"] == "tick" {
                        let mut done = json!({"v":1,"type":"tick_done","id":format!("t{n}"),
                            "name":value["name"],"tick":value["tick"]});
                        if value["name"]
                            .as_str()
                            .is_some_and(|name| name.starts_with("fail"))
                        {
                            done["error"] = json!("it broke");
                        }
                        say(done);
                    }
                }
                std::process::exit(0);
            }
            "goodbye" => {
                // Answers a stop with one last request, then exits once it is answered.
                for line in lines.by_ref() {
                    let Ok(line) = line else { break };
                    let value: Value = serde_json::from_str(&line).unwrap_or_default();
                    if value["type"] == "event" && value["event"] == "stop" {
                        say(json!({"v":1,"type":"bye","id":"bye","grace":value["grace_ms"]}));
                    }
                    if value["type"] == "reply" && value["id"] == "bye" {
                        std::process::exit(0);
                    }
                }
                std::process::exit(0);
            }
            "overlong" => {
                say(json!({"v":1,"type":"send_message","id":"big","text":"y".repeat(2048)}));
                say(json!({"v":1,"type":"done","id":"after"}));
            }
            "rate" => {
                for i in 0..100 {
                    say(json!({"v":1,"type":"send_message","id":format!("r{i}"),"text":"x"}));
                }
                let mut limited = 0;
                let mut answered = 0;
                while answered < 100 {
                    let Some(Ok(line)) = lines.next() else { break };
                    let value: Value = serde_json::from_str(&line).unwrap_or_default();
                    if value["type"] == "reply" {
                        answered += 1;
                        if value["error"] == "rate_limited" {
                            limited += 1;
                        }
                    }
                }
                // Let the budget refill, so the report itself is not refused.
                std::thread::sleep(std::time::Duration::from_millis(500));
                say(json!({"v":1,"type":"report","id":"report","limited":limited}));
            }
            _ => {
                say(json!({"v":1,"type":"send_message","id":"1","text":"hi"}));
            }
        }
        for line in lines {
            let Ok(line) = line else { break };
            let value: Value = serde_json::from_str(&line).unwrap_or_default();
            if value["type"] == "ping" {
                say(json!({"v":1,"type":"pong","t":value["t"]}));
            }
            if value["type"] == "reply" && value["id"] == "1" {
                say(json!({"v":1,"type":"done","id":"2","echo":value["result"]}));
            }
            if value["type"] == "event" && value["event"] == "stop" {
                std::process::exit(0);
            }
            if value["type"] == "event" {
                say(json!({"v":1,"type":"seen","id":"3","event":value["event"]}));
            }
        }
        std::process::exit(0);
    }

    struct SlowHost {
        started: Arc<tokio::sync::Notify>,
    }

    impl Host for SlowHost {
        fn hello(&self, bot: &str) -> BoxFuture<'_, Value> {
            let hello = protocol::hello(bot, "00", json!([]));
            Box::pin(async move { hello })
        }
        fn handle<'a>(
            &'a self,
            _bot: &'a str,
            _kind: &'a str,
            _body: Value,
        ) -> BoxFuture<'a, Result<Value, Refusal>> {
            self.started.notify_one();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(120)).await;
                Ok(json!({}))
            })
        }
    }

    #[derive(Default)]
    struct Recorder {
        hellos: AtomicU64,
        ends: AtomicU64,
        requests: Mutex<Vec<(String, Value)>>,
    }

    impl Host for Recorder {
        fn hello(&self, bot: &str) -> BoxFuture<'_, Value> {
            self.hellos.fetch_add(1, Ordering::Relaxed);
            let hello = protocol::hello(bot, "00", json!([]));
            Box::pin(async move { hello })
        }
        fn handle<'a>(
            &'a self,
            _bot: &'a str,
            kind: &'a str,
            body: Value,
        ) -> BoxFuture<'a, Result<Value, Refusal>> {
            self.requests.lock().unwrap().push((kind.to_owned(), body));
            Box::pin(async move { Ok(json!({"message_id": "m1"})) })
        }
        fn ended(&self) {
            self.ends.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn spec(mode: &str) -> Spec {
        Spec {
            name: format!("fake-{mode}"),
            program: std::env::current_exe().unwrap().display().to_string(),
            args: vec![
                "--exact".into(),
                "supervisor::tests::fake_bot".into(),
                "--nocapture".into(),
                "--test-threads".into(),
                "1".into(),
            ],
            dir: std::env::temp_dir(),
            env: vec![(MODE.into(), mode.into())],
            tmp: None,
            bots_dir: None,
            config_dir: None,
        }
    }

    async fn until(what: &str, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !check() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// N2: a stopped script's process is gone, not left running (Linux, where its pid can be
    /// looked up in /proc).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_stopped_scripts_process_is_gone() {
        let host = Arc::new(Recorder::default());
        let handle = spawn(spec("silent"), Limits::default(), host.clone());
        until("the script to start", || {
            handle.pid.load(Ordering::Relaxed) != 0
        })
        .await;
        let pid = handle.pid.load(Ordering::Relaxed);
        let proc_dir = std::path::PathBuf::from(format!("/proc/{pid}"));
        assert!(proc_dir.exists());
        handle.stop();
        until("the stopped script to be gone", || {
            !proc_dir.exists()
                || std::fs::read_to_string(proc_dir.join("stat"))
                    .is_ok_and(|stat| stat.contains(") Z "))
        })
        .await;
    }

    /// C3: `wait_stopped` returns only after the supervisor reaped its child.
    #[tokio::test]
    async fn wait_stopped_confirms_the_child_is_gone() {
        let host = Arc::new(Recorder::default());
        let handle = spawn(spec("silent"), Limits::default(), host);
        until("the script to start", || {
            handle.pid.load(Ordering::Relaxed) != 0
        })
        .await;
        handle.stop();
        assert!(handle.wait_stopped(Duration::from_secs(10)).await);
        assert_eq!(
            handle.pid.load(Ordering::Relaxed),
            0,
            "the supervisor confirmed the child is gone"
        );
    }

    /// C3a: a stop is seen while a request is pending, instead of after its 120 s deadline.
    #[tokio::test]
    async fn a_stop_ends_a_pending_request_promptly() {
        let started = Arc::new(tokio::sync::Notify::new());
        let host = Arc::new(SlowHost {
            started: Arc::clone(&started),
        });
        let handle = spawn(spec("x"), Limits::default(), host);
        started.notified().await;
        handle.stop();
        let stopped = tokio::time::timeout(
            Duration::from_secs(2),
            handle.wait_stopped(Duration::from_secs(10)),
        )
        .await
        .expect("the stop was seen promptly");
        assert!(stopped);
    }

    /// C3a: the shutdown wait itself gives up at its deadline.
    #[tokio::test]
    async fn wait_stopped_gives_up_at_its_deadline() {
        let (_finished, finished) = watch::channel(false);
        let (events, _queue) = mpsc::channel(1);
        let (stop, _stopped) = watch::channel(false);
        let handle = Handle {
            events,
            dropped_events: Arc::new(AtomicU64::new(0)),
            starts: Arc::new(AtomicU64::new(0)),
            pid: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            stop,
            finished,
        };
        let started = Instant::now();
        assert!(!handle.wait_stopped(Duration::from_millis(100)).await);
        assert!(started.elapsed() >= Duration::from_millis(90));
    }

    /// N1/R7-3: a sandboxed script has an empty root, hides the config and data folders, and
    /// sees only its package read-only, the SDKs and its own temporary folder.
    #[test]
    fn a_sandboxed_script_starts_inside_bwrap() {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("data/bots");
        let package = bots.join("x/package");
        let config = root.path().join("config");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir_all(bots.join("sdk-js")).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        let plain = command_line(&spec("x"), false);
        assert_eq!(plain.0, spec("x").program);

        let mut sandboxed = spec("x");
        sandboxed.dir = package.clone();
        sandboxed.bots_dir = Some(bots.clone());
        sandboxed.config_dir = Some(config.clone());
        let (program, args) = command_line(&sandboxed, true);
        assert_eq!(program, "bwrap");
        assert!(args.windows(2).any(|w| w == ["--proc", "/proc"]));
        assert!(args.contains(&"--unshare-pid".to_owned()));
        assert!(args.contains(&"--unshare-ipc".to_owned()));
        let config = config.display().to_string();
        assert!(
            args.windows(2).any(|w| w == ["--tmpfs", config.as_str()]),
            "the config folder is hidden"
        );
        let package = package.display().to_string();
        assert!(
            args.windows(3)
                .any(|w| w == ["--ro-bind", package.as_str(), package.as_str()]),
            "the package is bound read-only"
        );
        let split = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(args[split + 1], spec("x").program);
    }

    /// N1: capability verification is strict about both effective and permitted sets.
    #[cfg(target_os = "linux")]
    #[test]
    fn capability_verification_rejects_any_effective_or_permitted_bit() {
        let empty = [CapData {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        }; 2];
        assert!(capability_sets_are_empty(&empty));
        let mut effective = empty;
        effective[0].effective = 1;
        assert!(!capability_sets_are_empty(&effective));
        let mut permitted = empty;
        permitted[1].permitted = 1;
        assert!(!capability_sets_are_empty(&permitted));
        let mut inheritable = empty;
        inheritable[0].inheritable = 1;
        assert!(!capability_sets_are_empty(&inheritable));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cleanup_requires_the_same_bot_for_every_uid() {
        assert!(bot_uids_match(b"Name:\t\xff\nUid:\t42 42 42 42\n", 42).unwrap());
        assert!(!bot_uids_match(b"Uid:\t42 7 42 7\n", 42).unwrap());
        assert!(!bot_uids_match(b"Uid:\t7 7 7 7\n", 42).unwrap());
        assert!(bot_uids_match(b"Uid:\t42", 42).is_err());
        assert!(kill_uid_processes(RunAs { uid: 0, gid: 0 }).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_empty_uid_finishes_while_other_users_are_visible() {
        assert!(live_bot_processes(u32::MAX).unwrap().is_empty());
    }

    /// N1: a failed capability drop exits non-zero before signalling.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_capability_drop_signals_nothing() {
        use std::os::unix::process::CommandExt;
        let uid = 60_000 + (std::process::id() % 1_000);
        let run_as = RunAs { uid, gid: uid };
        let Ok(mut sentinel) = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("exec sleep 60")
            .uid(uid)
            .gid(uid)
            .spawn()
        else {
            eprintln!("skipped: no CAP_SETUID to start a sentinel as uid {uid}");
            return;
        };
        fail_privilege_drop_for_test(true);
        let result = kill_uid_processes(run_as);
        fail_privilege_drop_for_test(false);
        assert!(result.is_err(), "a failed drop must not report success");
        assert!(
            sentinel.try_wait().unwrap().is_none(),
            "the helper signalled a process after its capability drop failed"
        );
        let _ = sentinel.kill();
        let _ = sentinel.wait();
    }

    /// B1 (Linux, root or CAP_SETUID): a 2,000-level tree and 100k files clear without a depth
    /// or fixed-time limit.
    #[cfg(target_os = "linux")]
    #[test]
    fn clear_uid_tree_handles_a_deep_tree_and_many_files() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::process::CommandExt;
        let root = tempfile::tempdir().unwrap();
        let uid = 60_000 + (std::process::id() % 1_000);
        let run_as = RunAs { uid, gid: uid };
        let Ok(path) = std::ffi::CString::new(root.path().as_os_str().as_bytes()) else {
            return;
        };
        // SAFETY: the path is a valid NUL-terminated string.
        if unsafe { libc::chown(path.as_ptr(), uid, uid) } != 0 {
            eprintln!("skipped: cannot give the test folder to uid {uid}");
            return;
        }
        let script = r#"
            cd "$1"
            i=0
            while [ "$i" -lt 2000 ]; do mkdir d; cd d; i=$((i+1)); done
            : > file
            cd "$1"
            seq 1 100000 | sed 's/^/f/' | xargs -n 200 touch
        "#;
        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .arg("sh")
            .arg(root.path())
            .uid(uid)
            .gid(uid)
            .status();
        let Ok(status) = status else {
            eprintln!("skipped: no CAP_SETUID to build a tree as uid {uid}");
            return;
        };
        if !status.success() {
            eprintln!("skipped: the deep tree could not be built");
            return;
        }
        clear_uid_tree(run_as, root.path()).expect("clear the deep tree");
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            0,
            "the deep tree and its files are gone"
        );
    }

    /// C1 (Linux, root or CAP_SETUID): a pre-made clear name cannot stop the walk.
    #[cfg(target_os = "linux")]
    #[test]
    fn clear_uid_tree_steps_over_bait_names() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::process::CommandExt;
        let root = tempfile::tempdir().unwrap();
        let uid = 60_000 + (std::process::id() % 1_000);
        let run_as = RunAs { uid, gid: uid };
        let Ok(path) = std::ffi::CString::new(root.path().as_os_str().as_bytes()) else {
            return;
        };
        // SAFETY: the path is a valid NUL-terminated string.
        if unsafe { libc::chown(path.as_ptr(), uid, uid) } != 0 {
            eprintln!("skipped: cannot give the test folder to uid {uid}");
            return;
        }
        let script = r#"
            cd "$1"
            mkdir -p .yappers-clear-0 a/b/c
            : > .yappers-clear-0/x
            : > a/b/c/file
        "#;
        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .arg("sh")
            .arg(root.path())
            .uid(uid)
            .gid(uid)
            .status();
        let Ok(status) = status else {
            eprintln!("skipped: no CAP_SETUID to build the baited tree as uid {uid}");
            return;
        };
        if !status.success() {
            eprintln!("skipped: the baited tree could not be built");
            return;
        }
        clear_uid_tree(run_as, root.path()).expect("clear the baited tree");
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            0,
            "the bait and the nested tree are gone"
        );
    }

    /// C1: the flattening name carries the run seed and a step.
    #[cfg(target_os = "linux")]
    fn clear_name(seed: u64, counter: u64) -> String {
        use std::ffi::CStr;
        let mut scratch = [0 as libc::c_char; 64];
        // SAFETY: the buffer is 64 bytes, enough for the fixed name.
        unsafe {
            write_move_name(scratch.as_mut_ptr(), seed, counter);
            CStr::from_ptr(scratch.as_ptr())
                .to_string_lossy()
                .into_owned()
        }
    }

    #[cfg(target_os = "linux")]
    fn open_test_dir(path: &std::path::Path) -> libc::c_int {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return -1;
        };
        // SAFETY: the path is a valid NUL-terminated string.
        unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn clear_names_carry_the_run_seed_and_a_step() {
        let first = clear_name(0x0123_4567_89ab_cdef, 0);
        let second = clear_name(0x0123_4567_89ab_cdef, 1);
        let other = clear_name(0xfedc_ba98_7654_3210, 0);
        assert_eq!(first, ".yappers-clear-0123456789abcdef-0");
        assert_ne!(first, second);
        assert_ne!(first, other);
        assert!(first.len() < 64);
    }

    /// C1: a pre-made destination name moves the entry to the next step and leaves the bait.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_taken_clear_name_moves_to_the_next_step() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("child");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("x"), b"x").unwrap();
        let seed = 0x0123_4567_89ab_cdef;
        let bait = clear_name(seed, 0);
        std::fs::create_dir(root.path().join(&bait)).unwrap();
        std::fs::write(root.path().join(&bait).join("keep"), b"keep").unwrap();
        let source = std::ffi::CString::new("x").unwrap();
        let root_fd = open_test_dir(root.path());
        let child_fd = open_test_dir(&child);
        assert!(root_fd >= 0 && child_fd >= 0);
        let mut counter = 0_u64;
        let mut scratch = [0 as libc::c_char; 64];
        // SAFETY: both descriptors are open directories and the name is NUL-terminated.
        let moved = unsafe {
            move_entry_unique(
                child_fd,
                source.as_ptr(),
                root_fd,
                seed,
                &mut counter,
                std::ptr::null(),
                scratch.as_mut_ptr(),
            )
        };
        // SAFETY: the descriptors were opened above and are not used again.
        unsafe {
            libc::close(child_fd);
            libc::close(root_fd);
        }
        assert!(moved, "the entry is moved");
        // The counter is the next name to try: name 0 was taken, name 1 was used.
        assert_eq!(counter, 2, "the taken name is skipped");
        assert!(root.path().join(clear_name(seed, 1)).is_file());
        assert!(
            root.path().join(&bait).join("keep").is_file(),
            "the bait is untouched"
        );
        assert!(!child.join("x").exists());
    }

    /// C1: the name of the folder being emptied is never used for its child.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_emptied_folders_name_is_never_used() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("child");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("y"), b"y").unwrap();
        let seed = 0x0123_4567_89ab_cdef;
        let avoid_name = clear_name(seed, 0);
        let avoid = std::ffi::CString::new(avoid_name.clone()).unwrap();
        let source = std::ffi::CString::new("y").unwrap();
        let root_fd = open_test_dir(root.path());
        let child_fd = open_test_dir(&child);
        assert!(root_fd >= 0 && child_fd >= 0);
        let mut counter = 0_u64;
        let mut scratch = [0 as libc::c_char; 64];
        // SAFETY: both descriptors are open directories and both names are NUL-terminated.
        let moved = unsafe {
            move_entry_unique(
                child_fd,
                source.as_ptr(),
                root_fd,
                seed,
                &mut counter,
                avoid.as_ptr(),
                scratch.as_mut_ptr(),
            )
        };
        // SAFETY: the descriptors were opened above and are not used again.
        unsafe {
            libc::close(child_fd);
            libc::close(root_fd);
        }
        assert!(moved, "the entry is moved");
        // The counter is the next name to try: name 0 is the emptied folder, name 1 was used.
        assert_eq!(counter, 2, "the emptied folder's name is skipped");
        assert!(!root.path().join(&avoid_name).exists());
        assert!(root.path().join(clear_name(seed, 1)).is_file());
    }

    /// N2 (Linux, root or CAP_SETUID): the uid helper empties a 0700 bot subfolder recursively.
    #[cfg(target_os = "linux")]
    #[test]
    fn clear_uid_tree_removes_a_private_bot_subfolder() {
        use std::os::unix::process::CommandExt;
        let root = tempfile::tempdir().unwrap();
        let uid = 60_000 + (std::process::id() % 1_000);
        let run_as = RunAs { uid, gid: uid };
        let script = "mkdir -m 700 \"$1\" && printf x > \"$1/f\"";
        let Ok(status) = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .arg("sh")
            .arg(root.path().join("d"))
            .uid(uid)
            .gid(uid)
            .status()
        else {
            eprintln!("skipped: no CAP_SETUID to create a private subfolder as uid {uid}");
            return;
        };
        if !status.success() {
            eprintln!("skipped: the private subfolder could not be created");
            return;
        }
        clear_uid_tree(run_as, root.path()).expect("clear the bot's temporary folder");
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            0,
            "the private subfolder and its file are gone"
        );
    }

    /// R7-2 (Linux, root or CAP_SETUID): a double-forked sleeper is killed by the uid helper,
    /// so a freed uid has no process left before another bot may get it.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_uid_helper_kills_a_double_forked_sleeper() {
        use std::os::unix::process::CommandExt;
        let uid = 61_000 + (std::process::id() % 1_000);
        let run_as = RunAs { uid, gid: uid };
        assert!(
            live_bot_processes(uid).unwrap().is_empty(),
            "test uid in use"
        );
        let spawned = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("(sleep 300 >/dev/null 2>&1 &)")
            .uid(uid)
            .gid(uid)
            .spawn();
        let Ok(mut child) = spawned else {
            eprintln!("skipped: no CAP_SETUID to start a process as uid {uid}");
            return;
        };
        let _ = child.wait();
        let deadline = Instant::now() + Duration::from_secs(10);
        while live_bot_processes(uid).unwrap().is_empty() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!live_bot_processes(uid).unwrap().is_empty());
        let mut sentinel = std::process::Command::new("/bin/sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let mut unreaped = std::process::Command::new("/bin/sleep")
            .arg("60")
            .uid(uid)
            .gid(uid)
            .spawn()
            .unwrap();
        kill_uid_processes(run_as).expect("kill the script user's processes");
        kill_uid_processes(run_as).expect("a zombie cannot block uid reuse");
        assert!(unreaped.try_wait().unwrap().is_some());
        assert!(sentinel.try_wait().unwrap().is_none());
        sentinel.kill().unwrap();
        sentinel.wait().unwrap();
        assert!(live_bot_processes(uid).unwrap().is_empty());
    }

    /// N1: a script's temporary files go to its own folder, not the server's.
    #[test]
    fn a_script_gets_its_own_temporary_folder() {
        let mut with_tmp = spec("x");
        with_tmp.tmp = Some(std::path::PathBuf::from("/bots/x/tmp"));
        let env = script_env(&with_tmp, |name| Some(format!("/server/{name}").into()));
        for name in ["TMPDIR", "TMP", "TEMP"] {
            let values: Vec<_> = env.iter().filter(|(n, _)| n == name).collect();
            assert_eq!(values.len(), 1, "{name}");
            assert_eq!(values[0].1, std::ffi::OsString::from("/bots/x/tmp"));
        }
    }

    fn kinds(host: &Recorder) -> Vec<String> {
        host.requests
            .lock()
            .unwrap()
            .iter()
            .map(|(k, _)| k.clone())
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_echo_bot_gets_its_reply_and_events() {
        let host = Arc::new(Recorder::default());
        let handle = spawn(spec("echo"), Limits::default(), host.clone());
        until("the echo", || kinds(&host).contains(&"done".to_owned())).await;
        let done = host
            .requests
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == "done")
            .unwrap()
            .1
            .clone();
        assert_eq!(done["echo"]["message_id"], "m1");
        handle.send_event(protocol::event("member_joined", json!({"account":"aa"})));
        until("the event", || kinds(&host).contains(&"seen".to_owned())).await;
        assert_eq!(host.hellos.load(Ordering::Relaxed), 1);
        handle.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_crashing_bot_is_restarted_with_backoff() {
        let host = Arc::new(Recorder::default());
        let handle = spawn(spec("crash"), Limits::default(), host.clone());
        until("a restart", || handle.starts.load(Ordering::Relaxed) >= 2).await;
        assert!(host.hellos.load(Ordering::Relaxed) >= 1);
        // Every ended run is reported, before the next one says hello.
        until("the first run's end", || {
            host.ends.load(Ordering::Relaxed) >= 1
        })
        .await;
        handle.stop();
    }

    /// A stopped script gets a `stop` event and its requests are still answered until it
    /// exits, well inside its grace.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_script_gets_a_stop_event_and_may_say_goodbye() {
        let host = Arc::new(Recorder::default());
        let limits = Limits {
            stop_grace: Duration::from_secs(20),
            ..Limits::default()
        };
        let handle = spawn(spec("goodbye"), limits, host.clone());
        until("the hello", || host.hellos.load(Ordering::Relaxed) >= 1).await;
        let started = Instant::now();
        handle.stop();
        assert!(handle.wait_stopped(Duration::from_secs(15)).await);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the script's own exit ended the stop, not the grace"
        );
        let requests = host.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert_eq!(requests[0].0, "bye");
        assert_eq!(requests[0].1["grace"], 20_000);
        assert_eq!(host.ends.load(Ordering::Relaxed), 1);
    }

    /// A script that ignores its `stop` is killed once its grace passes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_script_ignoring_its_stop_is_killed_after_the_grace() {
        let host = Arc::new(Recorder::default());
        let limits = Limits {
            stop_grace: Duration::from_millis(500),
            ..Limits::default()
        };
        let handle = spawn(spec("silent"), limits, host.clone());
        until("the script to start", || {
            handle.pid.load(Ordering::Relaxed) != 0
        })
        .await;
        until("the hello", || host.hellos.load(Ordering::Relaxed) >= 1).await;
        let started = Instant::now();
        handle.stop();
        assert!(handle.wait_stopped(Duration::from_secs(10)).await);
        assert!(started.elapsed() >= Duration::from_millis(450));
        assert_eq!(handle.pid.load(Ordering::Relaxed), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_flooding_bot_is_cut_off_and_restarted() {
        let host = Arc::new(Recorder::default());
        let limits = Limits {
            flood_bytes: 64 * 1024,
            flood_seconds: 1,
            ..Limits::default()
        };
        let handle = spawn(spec("flood"), limits, host.clone());
        until("the flood restart", || {
            handle.starts.load(Ordering::Relaxed) >= 2
        })
        .await;
        handle.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bot_that_misses_a_ping_is_restarted() {
        let host = Arc::new(Recorder::default());
        let limits = Limits {
            ping_interval: Duration::from_millis(300),
            ..Limits::default()
        };
        let handle = spawn(spec("silent"), limits, host.clone());
        until("the ping restart", || {
            handle.starts.load(Ordering::Relaxed) >= 2
        })
        .await;
        handle.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_overlong_line_is_dropped_and_the_next_one_read() {
        let host = Arc::new(Recorder::default());
        let limits = Limits {
            max_line: 1024,
            ..Limits::default()
        };
        let handle = spawn(spec("overlong"), limits, host.clone());
        until("the line after", || {
            kinds(&host).contains(&"done".to_owned())
        })
        .await;
        assert!(!kinds(&host).contains(&"send_message".to_owned()));
        handle.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn commands_past_the_rate_answer_rate_limited() {
        let host = Arc::new(Recorder::default());
        let limits = Limits {
            rate: 10,
            ..Limits::default()
        };
        let handle = spawn(spec("rate"), limits, host.clone());
        until("the report", || kinds(&host).contains(&"report".to_owned())).await;
        let report = host
            .requests
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == "report")
            .unwrap()
            .1
            .clone();
        let limited = report["limited"].as_u64().unwrap();
        assert!((50..=90).contains(&limited), "{limited} of 100 limited");
        handle.stop();
    }

    #[tokio::test]
    async fn a_full_event_queue_drops_instead_of_waiting() {
        let host = Arc::new(Recorder::default());
        let mut spec = spec("echo");
        spec.program = "/nonexistent/program".into();
        let limits = Limits {
            event_queue: 2,
            ..Limits::default()
        };
        let handle = spawn(spec, limits, host);
        for _ in 0..10 {
            handle.send_event(json!({"v":1}));
        }
        assert!(handle.dropped_events.load(Ordering::Relaxed) >= 8);
        handle.stop();
    }

    /// A host that keeps only the log lines.
    #[derive(Default)]
    struct LogSink(Mutex<Vec<String>>);

    impl Host for LogSink {
        fn hello(&self, bot: &str) -> BoxFuture<'_, Value> {
            let hello = protocol::hello(bot, "00", json!([]));
            Box::pin(async move { hello })
        }
        fn log(&self, line: &str) {
            self.0.lock().unwrap().push(line.to_owned());
        }
        fn handle<'a>(
            &'a self,
            _bot: &'a str,
            _kind: &'a str,
            _body: Value,
        ) -> BoxFuture<'a, Result<Value, Refusal>> {
            Box::pin(async move { Ok(json!({})) })
        }
    }

    /// H1: no server secret, nor a path to one, reaches a script's environment.
    #[test]
    fn a_scripts_environment_carries_no_server_secret() {
        let server_env = |name: &str| -> Option<std::ffi::OsString> {
            match name {
                "PATH" => Some("/usr/bin".into()),
                "HOME" => Some("/home/yappers".into()),
                _ => None,
            }
        };
        let secrets = [
            "YAPPERS_SERVER_PASSPHRASE",
            "YAPPERS_SERVER_KEY_FILE",
            "YAPPERS_SERVER_CONFIG_DIR",
            "YAPPERS_SERVER_DATA_DIR",
        ];
        let mut env = script_env(&spec("x"), server_env);
        // Whatever the server's environment holds, only the allowlist is read from it.
        let everything = |name: &str| -> Option<std::ffi::OsString> {
            Some(format!("/etc/yappers-server/{name}").into())
        };
        env.extend(script_env(&spec("x"), everything));
        for (name, value) in &env {
            assert!(!secrets.contains(&name.as_str()), "{name}");
            // The allowlist, the bot's name, and the test spec's own extra (the fake bot mode).
            assert!(
                ENV_ALLOW.contains(&name.as_str())
                    || name == "YAPPERS_BOT_NAME"
                    || spec("x").env.iter().any(|(extra, _)| extra == name),
                "{name}"
            );
            let value = value.to_string_lossy();
            assert!(
                !value.contains("server.key") && !value.contains("control"),
                "{value}"
            );
        }
    }

    /// L5/L6: stderr is read line by line with a per-line cap and a per-second meter, never
    /// a total cap, and each kept line is marked as the script's.
    #[tokio::test]
    async fn stderr_lines_are_capped_metered_and_marked() {
        let host = Arc::new(LogSink::default());
        let mut input = Vec::new();
        input.extend_from_slice(&vec![b'a'; 20_000]);
        input.push(b'\n');
        for i in 0..300 {
            input.extend_from_slice(format!("line {i}\n").as_bytes());
        }
        log_stderr(&input[..], host.clone() as Arc<dyn Host>).await;
        let lines = host.0.lock().unwrap().clone();
        assert!(lines.iter().all(|l| l.starts_with("[script] ")));
        assert_eq!(lines[0].len(), "[script] ".len() + STDERR_LINE_BYTES);
        assert_eq!(lines.len(), STDERR_LINES_PER_SECOND as usize);
        // A later stream is not cut off by the earlier one's total.
        let host = Arc::new(LogSink::default());
        let big = "z".repeat(1024) + "\n";
        let input = big.repeat(STDERR_LINES_PER_SECOND as usize);
        log_stderr(input.as_bytes(), host.clone() as Arc<dyn Host>).await;
        assert_eq!(
            host.0.lock().unwrap().len(),
            STDERR_LINES_PER_SECOND as usize
        );
    }
}

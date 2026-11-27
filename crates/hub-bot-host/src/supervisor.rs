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
//! - **Isolation:** its environment is cleared to a short allowlist, so no server secret
//!   (key file path, passphrase) reaches it, and its folder is its package. With
//!   [`Limits::run_as`] (a server's `YAPPERS_SERVER_SCRIPT_USER`, Unix) it runs as that
//!   low-privilege user, which cannot read the server key, the control socket or the accounts;
//!   without it, it runs with the server user's rights. docs/bots.md ("Security") says what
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
    fn handle<'a>(
        &'a self,
        bot: &'a str,
        kind: &'a str,
        body: Value,
    ) -> BoxFuture<'a, Result<Value, Refusal>>;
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
        }
    }
}

/// How to start a bot.
#[derive(Clone, Debug)]
pub struct Spec {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub dir: std::path::PathBuf,
    /// Extra environment beside the allowlist (tests only set it).
    pub env: Vec<(String, String)>,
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
    stop: watch::Sender<bool>,
}

impl Handle {
    /// Queues an event; a full queue drops it (counted), never waits.
    pub fn send_event(&self, event: Value) {
        if self.events.try_send(event).is_err() {
            self.dropped_events.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn stop(&self) {
        let _ = self.stop.send(true);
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

/// Starts supervising `spec`; the bot runs until the handle is stopped or dropped.
pub fn spawn(spec: Spec, limits: Limits, host: Arc<dyn Host>) -> Handle {
    let (events, mut queue) = mpsc::channel(limits.event_queue.max(1));
    let (stop, mut stopped) = watch::channel(false);
    let starts = Arc::new(AtomicU64::new(0));
    let handle = Handle {
        events,
        dropped_events: Arc::new(AtomicU64::new(0)),
        starts: Arc::clone(&starts),
        stop,
    };
    tokio::spawn(async move {
        let mut backoff = Backoff::default();
        loop {
            if *stopped.borrow() {
                return;
            }
            let started = Instant::now();
            starts.fetch_add(1, Ordering::Relaxed);
            let ended = match start(&spec, limits.run_as) {
                Ok(child) => run(&spec, &limits, &host, child, &mut queue, &mut stopped).await,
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

/// The whole environment a script starts with, from the server's (`lookup`): the allowlist,
/// its name, and a test's extras. Nothing else of the server's environment passes.
pub fn script_env(
    spec: &Spec,
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<(String, std::ffi::OsString)> {
    let mut env: Vec<(String, std::ffi::OsString)> = ENV_ALLOW
        .iter()
        .filter_map(|name| lookup(name).map(|value| ((*name).to_owned(), value)))
        .collect();
    env.push(("YAPPERS_BOT_NAME".to_owned(), spec.name.clone().into()));
    for (name, value) in &spec.env {
        env.push((name.clone(), value.into()));
    }
    env
}

fn start(spec: &Spec, run_as: Option<RunAs>) -> std::io::Result<Child> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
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

/// One run of the child, until it exits, misbehaves or the bot is stopped.
async fn run(
    spec: &Spec,
    limits: &Limits,
    host: &Arc<dyn Host>,
    mut child: Child,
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

    let hello = host.hello(&spec.name).await;
    if stdin.write_all(&protocol::encode(&hello)).await.is_err() {
        return Ended::Failed("stdin closed".into());
    }
    let mut bucket = TokenBucket::new(limits.rate, Instant::now());
    let mut ping = tokio::time::interval(limits.ping_interval);
    ping.tick().await;
    let mut awaiting_pong: Option<u64> = None;
    let mut ping_counter = 0_u64;
    loop {
        tokio::select! {
            // Returning drops the child, which kills it (`kill_on_drop`).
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
                if stdin.write_all(&protocol::encode(&protocol::ping(ping_counter))).await.is_err() {
                    return Ended::Failed("stdin closed".into());
                }
            }
            event = queue.recv() => {
                let Some(event) = event else { return Ended::Stopped };
                if stdin.write_all(&protocol::encode(&event)).await.is_err() {
                    return Ended::Failed("stdin closed".into());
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
                        if bucket.take(Instant::now()) {
                            match tokio::time::timeout(REQUEST_DEADLINE, host.handle(&spec.name, &kind, body)).await {
                                Ok(Ok(result)) => protocol::ok(&id, result),
                                Ok(Err(refusal)) => protocol::error(&id, &refusal),
                                Err(_) => protocol::error(&id, &Refusal::new(ErrorCode::TimedOut, "the request took too long")),
                            }
                        } else {
                            protocol::error(&id, &Refusal::new(ErrorCode::RateLimited, "over 50 commands a second"))
                        }
                    }
                };
                if stdin.write_all(&protocol::encode(&reply)).await.is_err() {
                    return Ended::Failed("stdin closed".into());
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
mod tests {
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
        out.write_all(
            b"
",
        )
        .unwrap();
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
            if value["type"] == "event" {
                say(json!({"v":1,"type":"seen","id":"3","event":value["event"]}));
            }
        }
        std::process::exit(0);
    }

    #[derive(Default)]
    struct Recorder {
        hellos: AtomicU64,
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
    }

    fn spec(mode: &str) -> Spec {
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
        }
    }

    async fn until(what: &str, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !check() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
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
        handle.stop();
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

//! Runs one bot script as a child process and keeps it running.
//!
//! - **Transport:** NDJSON over the child's stdin (server to bot) and stdout (bot to server);
//!   its stderr goes to the server log under the bot's name.
//! - **Restarts:** a bot that exits, floods or stops answering pings is restarted after
//!   [`Backoff`] (1 s doubling to 60 s; a minute's good run starts it over).
//! - **Bounds:** a line longer than [`Limits::max_line`] is dropped; commands past
//!   [`Limits::rate`] a second answer `rate_limited`; events wait in a queue of
//!   [`Limits::event_queue`] and the ones that do not fit are dropped and counted, so a slow
//!   bot never holds the server up; output over [`Limits::flood_bytes`] a second for
//!   [`Limits::flood_seconds`] seconds in a row restarts the bot.
//! - **Isolation:** the script runs with the server user's rights; the operator trusts their
//!   own scripts. Nothing of the account's keys or the server password reaches it: its
//!   environment is cleared to a short allowlist.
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
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, watch},
};

/// How long one request may run (a send waiting for the network) before it answers
/// `timed_out`; requests run one at a time per bot.
const REQUEST_DEADLINE: Duration = Duration::from_secs(120);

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
            let ended = match start(&spec) {
                Ok(child) => run(&spec, &limits, &host, child, &mut queue, &mut stopped).await,
                Err(error) => Ended::Failed(format!("cannot start: {error}")),
            };
            match ended {
                Ended::Stopped => return,
                Ended::Failed(reason) => {
                    tracing::warn!(bot = %spec.name, %reason, "bot stopped; restarting");
                    host.log(&format!("stopped: {reason}; restarting"));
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

fn start(spec: &Spec) -> std::io::Result<Child> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.dir)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for name in ENV_ALLOW {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env("YAPPERS_BOT_NAME", &spec.name);
    for (name, value) in &spec.env {
        command.env(name, value);
    }
    command.spawn()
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
    let log_host = Arc::clone(host);
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr.take(64 * 1024 * 1024)).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            log_host.log(&line);
        }
    });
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
}

//! Recent tracing events: a 5 MiB memory ring plus three rotating 2 MiB files under
//! `<app data>/logs`. Redaction runs before either capture, and again on export; the values of
//! id fields become salted tags (`log_redaction::tag_ids`).
//!
//! The files are encrypted at rest (ADR 0067): each line is one append-only record, its length
//! (u32, little endian) then the line sealed with XChaCha20-Poly1305 under the data folder's log
//! key. A torn last record ends the read and is cut back at open, so the writer never appends
//! inside it; "Save logs" and the ZIP export decrypt the files.
//!
//! What is kept: the warnings of every crate and the info lines of Hub's own (`hub_app`, this
//! crate); `RUST_LOG` overrides that. With `HUB_TRACE_LATENCY` set the lines also go to stderr and
//! the latency events are kept too.

use hub_core::sync::LockExt;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

use crate::latency_trace;

/// The most log text kept: the newest 5 MiB, in whole lines.
pub(crate) const LOG_CAPTURE_MAX_BYTES: usize = 5 * 1024 * 1024;
/// The most one log file holds, records included: three of them make the 6 MiB cap.
pub(crate) const LOG_FILE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// A log record's purpose name, bound into its sealing.
const LOG_PURPOSE: &str = "app-log";
/// What a record adds to its line: the length, the layout tag, the nonce and the tag.
#[cfg(test)]
pub(crate) const RECORD_OVERHEAD: usize = 4 + 4 + 24 + 16;
/// The longest line kept whole; a longer one is cut and says so.
const LOG_LINE_MAX_BYTES: usize = 16 * 1024;
const LINE_CUT_MARK: &str = " ...[line cut]\n";
/// What is kept unless `RUST_LOG` says otherwise.
const KEPT_DIRECTIVES: &str = "warn,hub_app=info,hub_desktop_lib=info,mainline=error";
/// The same, with the latency trace's events.
const TRACED_DIRECTIVES: &str =
    "warn,hub_app=info,hub_desktop_lib=info,hub_latency=info,mainline=error";

/// A byte-bounded queue of log lines, oldest first: a push drops the oldest whole lines until
/// what is kept fits `limit` again, so the text always starts at the start of a line.
struct LogRing {
    lines: VecDeque<String>,
    bytes: usize,
    limit: usize,
}

impl LogRing {
    const fn new(limit: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    fn push(&mut self, line: String) {
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.bytes > self.limit {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
        }
    }
}

static RING: Mutex<LogRing> = Mutex::new(LogRing::new(LOG_CAPTURE_MAX_BYTES));
static FILES: Mutex<Option<RotatingLogs>> = Mutex::new(None);
/// The install's id-tag salt, once the data folder's key opened; a random one per process
/// before that.
static ID_SALT: Mutex<Option<[u8; 32]>> = Mutex::new(None);

fn id_salt() -> [u8; 32] {
    let mut salt = ID_SALT.lock_unpoisoned();
    *salt.get_or_insert_with(|| {
        let mut random = [0_u8; 32];
        let _ = hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut random);
        random
    })
}

const LOG_NAMES: [&str; 3] = ["app.log", "app.1.log", "app.2.log"];
/// The most the current and rotated log files hold together.
pub(crate) const LOG_FILES_MAX_BYTES: usize = LOG_FILE_MAX_BYTES * LOG_NAMES.len();

/// The timestamp at the start of a tracing line (`YYYY-MM-DDTHH:MM:SS`, optional fractional
/// seconds, then `Z`), if it has one.
fn line_timestamp(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if !([0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
        .into_iter()
        .all(|index| bytes[index].is_ascii_digit()))
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let mut end = 19;
    if bytes.get(end) == Some(&b'.') {
        end += 1;
        let start = end;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        if end == start {
            return None;
        }
    }
    if bytes.get(end) != Some(&b'Z') {
        return None;
    }
    line.get(..end + 1)
}

/// The first and last timestamp in `text` (their first and last log lines), for a saved section.
pub(crate) fn time_range(text: &str) -> Option<(&str, &str)> {
    let mut stamps = text.lines().filter_map(line_timestamp);
    let first = stamps.next()?;
    let last = stamps.next_back().unwrap_or(first);
    Some((first, last))
}

struct RotatingLogs {
    folder: PathBuf,
    limit: usize,
    file: Option<File>,
    bytes: u64,
    sealer: hub_crypto::data_at_rest::SealedFiles,
}

/// The lines of the records in `bytes` and how many bytes the last good record ends at; a record
/// that is torn or does not open ends the read (a crash mid-write, or a file of another key).
fn open_records_with_len(
    sealer: &hub_crypto::data_at_rest::SealedFiles,
    bytes: &[u8],
) -> (String, usize) {
    let mut text = String::new();
    let mut read = 0;
    let mut rest = bytes;
    while rest.len() >= 4 {
        let length = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        let Some(sealed) = rest[4..].get(..length) else {
            break;
        };
        let Ok(line) = sealer.open(LOG_PURPOSE, sealed) else {
            break;
        };
        text.push_str(&String::from_utf8_lossy(&line));
        read += 4 + length;
        rest = &rest[4 + length..];
    }
    (text, read)
}

/// The lines of the records in `bytes`, in order; a torn tail is not read.
fn open_records(sealer: &hub_crypto::data_at_rest::SealedFiles, bytes: &[u8]) -> String {
    open_records_with_len(sealer, bytes).0
}

impl RotatingLogs {
    fn new(
        data_dir: &Path,
        limit: usize,
        sealer: hub_crypto::data_at_rest::SealedFiles,
    ) -> io::Result<Self> {
        let folder = data_dir.join("logs");
        fs::create_dir_all(&folder)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        }
        // A log another key or an older plain build wrote is not this install's to keep; a torn
        // tail (a crash or a failed write) is cut back to the last whole record, so the writer
        // appends after it instead of inside its length field.
        for name in LOG_NAMES {
            let path = folder.join(name);
            if let Ok(bytes) = fs::read(&path) {
                if bytes.is_empty() {
                    continue;
                }
                let (text, good) = open_records_with_len(&sealer, &bytes);
                if text.is_empty() {
                    fs::remove_file(&path)?;
                } else if good < bytes.len() {
                    OpenOptions::new()
                        .write(true)
                        .open(&path)?
                        .set_len(good as u64)?;
                }
            }
        }
        let mut logs = Self {
            folder,
            limit,
            file: None,
            bytes: 0,
            sealer,
        };
        let file = logs.open_file()?;
        logs.bytes = file.metadata()?.len();
        logs.file = Some(file);
        Ok(logs)
    }

    fn append(&mut self, text: &str) -> io::Result<()> {
        let result = self.append_line(text);
        if result.is_err() {
            // A later event retries opening the file. Never retain a failed handle.
            self.file = None;
        }
        result
    }

    fn sealed_record(&self, text: &str) -> io::Result<Vec<u8>> {
        let sealed = self
            .sealer
            .seal(LOG_PURPOSE, text.as_bytes(), &mut hub_crypto::OsEntropy)
            .map_err(io::Error::other)?;
        let mut record = Vec::with_capacity(4 + sealed.len());
        record.extend_from_slice(&(sealed.len() as u32).to_le_bytes());
        record.extend_from_slice(&sealed);
        Ok(record)
    }

    #[cfg(any(target_os = "android", test))]
    fn save_panic(&self, text: &str) -> io::Result<()> {
        let record = self.sealed_record(&kept_line(format!(
            "Rust at {} ms\n{text}\n",
            hub_core::time::unix_now_ms_saturating()
        )))?;
        let mut options = OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(self.folder.join("last-panic.log"))?;
        file.write_all(&record)?;
        file.sync_all()
    }

    fn append_line(&mut self, text: &str) -> io::Result<()> {
        let record = self.sealed_record(text)?;
        if record.len() > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "log line exceeds limit",
            ));
        }
        if self.bytes.saturating_add(record.len() as u64) > self.limit as u64 {
            // Close before renaming (especially on Windows).
            self.file = None;
            match fs::remove_file(self.folder.join(LOG_NAMES[2])) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            for index in (0..2).rev() {
                match fs::rename(
                    self.folder.join(LOG_NAMES[index]),
                    self.folder.join(LOG_NAMES[index + 1]),
                ) {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error),
                }
            }
            self.bytes = 0;
        }
        if self.file.is_none() {
            self.file = Some(self.open_file()?);
        }
        let Some(file) = self.file.as_mut() else {
            return Err(io::Error::other("log file unavailable"));
        };
        // A write that fails part-way must not leave a torn record for the next append to land
        // inside: the file goes back to its length before this record.
        let before = self.bytes;
        let mut remaining = record.as_slice();
        while !remaining.is_empty() {
            match file.write(remaining) {
                Ok(0) => {
                    let _ = file.set_len(before);
                    self.bytes = before;
                    return Err(io::ErrorKind::WriteZero.into());
                }
                Ok(written) => {
                    // Also track partial writes, so recovery needs no metadata call.
                    self.bytes += written as u64;
                    remaining = &remaining[written..];
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    let _ = file.set_len(before);
                    self.bytes = before;
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn open_file(&self) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(self.folder.join(LOG_NAMES[0]))
    }

    fn snapshot(&mut self) -> io::Result<Vec<(String, String)>> {
        if let Some(file) = self.file.as_mut()
            && let Err(error) = file.flush()
        {
            self.file = None;
            return Err(error);
        }
        // Only Android and tests append the crash file below.
        #[cfg_attr(not(any(target_os = "android", test)), allow(unused_mut))]
        let mut logs = read_log_folder(&self.folder, &self.sealer, self.limit)?;
        #[cfg(any(target_os = "android", test))]
        {
            let name = "last-panic.log";
            if let Some(bytes) = crash_bytes(&self.folder.join(name)) {
                let text = open_records(&self.sealer, &bytes);
                if !text.is_empty() {
                    logs.push((name.to_owned(), text));
                }
            }
        }
        Ok(logs)
    }
}

/// Decrypts the current and rotated log files in `folder`, oldest first.
fn read_log_folder(
    folder: &Path,
    sealer: &hub_crypto::data_at_rest::SealedFiles,
    limit: usize,
) -> io::Result<Vec<(String, String)>> {
    let mut logs = Vec::new();
    for name in LOG_NAMES.into_iter().rev() {
        let path = folder.join(name);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.len() > limit as u64 {
            return Err(io::Error::other("invalid log file"));
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(limit as u64)
            .read_to_end(&mut bytes)?;
        logs.push((name.to_owned(), open_records(sealer, &bytes)));
    }
    Ok(logs)
}

/// The decrypted log files of a data folder, for a test fixture that writes its own log dir.
#[cfg(test)]
pub(crate) fn snapshot_log_dir(
    data_dir: &Path,
    key: &hub_crypto::DataAtRestKey,
    limit: usize,
) -> io::Result<Vec<(String, String)>> {
    read_log_folder(
        &data_dir.join("logs"),
        &key.sealed_files(hub_crypto::DataPurpose::Logs),
        limit,
    )
}

#[cfg(any(target_os = "android", test))]
fn crash_bytes(path: &Path) -> Option<Vec<u8>> {
    const LIMIT: u64 = 32 * 1024;
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= LIMIT as usize).then_some(bytes)
}

/// Called by the panic hook before tracing. Never wait on a lock the panicking
/// thread may already hold. The message uses the same sealing and ID policy as app.log.
#[cfg(target_os = "android")]
pub(crate) fn save_panic(record: &str) {
    if let Ok(salt) = ID_SALT.try_lock()
        && let Some(salt) = salt.as_ref()
        && let Ok(files) = FILES.try_lock()
        && let Some(logs) = files.as_ref()
    {
        let _ = logs.save_panic(&crate::log_redaction::tag_ids(record, salt));
    }
}

#[cfg(target_os = "android")]
pub(crate) static ANDROID_FILES: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(any(target_os = "android", test))]
fn android_crashes(folder: &Path) -> Vec<(String, String)> {
    ["last-main.crash", "last-yapp.crash"]
        .into_iter()
        .filter_map(|name| {
            let bytes = crash_bytes(&folder.join(name))?;
            let text = String::from_utf8(bytes).ok()?;
            Some((name.to_owned(), crate::log_redaction::redact_secrets(&text)))
        })
        .collect()
}

/// Start persistence once the actual store directory is resolved and its data-at-rest key is
/// open, including startup events.
pub(crate) fn persist(data_dir: &Path) -> io::Result<()> {
    let key = hub_store::data_key::for_data_dir(data_dir).map_err(io::Error::other)?;
    *ID_SALT.lock_unpoisoned() = Some(*key.subkey(hub_crypto::DataPurpose::LogIds));
    let held = ring();
    let mut files = FILES.lock_unpoisoned();
    let lines = held.lines.clone();
    drop(held);
    // Records can enter the ring while startup events are written to disk.
    let mut logs = RotatingLogs::new(
        data_dir,
        LOG_FILE_MAX_BYTES,
        key.sealed_files(hub_crypto::DataPurpose::Logs),
    )?;
    let written = lines.iter().try_for_each(|line| logs.append(line));
    // Keep the writer installed after an initial write failure so later events can retry.
    *files = Some(logs);
    written
}

/// Closes the log file handles. Windows' Start fresh renames the data folder while this process
/// still runs: `app.log` inside it must not stay open, or the rename fails (D1). Logging keeps
/// going to the memory ring; [`persist`] installs the file writer again.
pub(crate) fn release() {
    *FILES.lock_unpoisoned() = None;
}

/// Forgets every line the ring still holds: a swap must not show the old account's log.
pub(crate) fn clear_ring() {
    *ring() = LogRing::new(LOG_CAPTURE_MAX_BYTES);
}

/// Adds one line to the memory ring, as the tracing layer does.
#[cfg(test)]
pub(crate) fn push_line_for_test(line: &str) {
    ring().push(format!("{line}\n"));
}

/// Whether the memory ring still holds `marker`.
#[cfg(test)]
pub(crate) fn ring_holds_for_test(marker: &str) -> bool {
    ring().lines.iter().any(|line| line.contains(marker))
}

/// Reading and rotation share a lock, so an export never races a rename.
pub(crate) fn export_snapshot() -> io::Result<Vec<(String, String)>> {
    let snapshot = log_snapshot()?;
    #[cfg(target_os = "android")]
    if let Some(folder) = ANDROID_FILES.get() {
        return Ok(snapshot
            .into_iter()
            .chain(android_crashes(folder))
            .collect());
    }
    Ok(snapshot)
}

fn log_snapshot() -> io::Result<Vec<(String, String)>> {
    let mut files = FILES.lock_unpoisoned();
    if let Some(logs) = files.as_mut() {
        return logs.snapshot();
    }
    drop(files);
    Ok(vec![(LOG_NAMES[0].to_owned(), recent_logs())])
}

/// A poisoned lock is still a ring: logging never fails, and never panics, because a thread died.
fn ring() -> MutexGuard<'static, LogRing> {
    RING.lock_unpoisoned()
}

/// `line` as it is kept: at most [`LOG_LINE_MAX_BYTES`], cut on a character boundary.
fn kept_line(mut line: String) -> String {
    if line.len() > LOG_LINE_MAX_BYTES {
        let mut cut = LOG_LINE_MAX_BYTES;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push_str(LINE_CUT_MARK);
    }
    line
}

fn record(bytes: &[u8]) -> String {
    // Redact before truncation: cutting a quoted secret must never expose its prefix.
    let line = kept_line(crate::log_redaction::tag_ids(
        &crate::log_redaction::redact_secrets(&String::from_utf8_lossy(bytes)),
        &id_salt(),
    ));
    // Drop the ring guard before waiting for FILES or doing any file I/O.
    ring().push(line.clone());
    if let Some(logs) = FILES.lock_unpoisoned().as_mut() {
        // Logging stays best effort (disk full, permissions); the ring remains available.
        let _ = logs.append(&line);
    }
    line
}

/// The kept lines, oldest first: the newest [`LOG_CAPTURE_MAX_BYTES`] at most.
pub(crate) fn recent_logs() -> String {
    let held = ring();
    let mut text = String::with_capacity(held.bytes);
    for line in &held.lines {
        text.push_str(line);
    }
    text
}

/// What the writer sends where: every line into the ring, and to stderr when this process traces.
#[derive(Clone, Copy)]
struct CaptureWriter {
    stderr: bool,
}

impl<'a> MakeWriter<'a> for CaptureWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        *self
    }
}

impl Write for CaptureWriter {
    /// One call is one formatted event, ending in its newline.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let line = record(bytes);
        if self.stderr {
            // The trace is best effort: a closed stderr never fails a log line.
            let _ = io::stderr().write_all(line.as_bytes());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The filter directives of a process that traces latency, or not.
const fn directives(traced: bool) -> &'static str {
    if traced {
        TRACED_DIRECTIVES
    } else {
        KEPT_DIRECTIVES
    }
}

/// Installs the subscriber; does nothing when one is installed already.
pub(crate) fn install() {
    let traced = latency_trace::enabled();
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(directives(traced)));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(CaptureWriter { stderr: traced })
        .with_ansi(false)
        .try_init();
}

#[cfg(test)]
#[path = "log_capture_tests.rs"]
mod tests;

/// The swarm tees its normal logger through the actual product capture writer.
#[cfg(feature = "swarm-hooks")]
pub(crate) fn swarm_writer() -> impl std::io::Write + Send {
    CaptureWriter { stderr: false }
}

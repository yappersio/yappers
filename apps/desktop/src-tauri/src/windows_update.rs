//! Run the verified NSIS installer outside the app process, preserving the old install.
//! The helper lives in app cache beside the install backup, so the installed executable can be
//! replaced or restored and a restore brings no helper into the install folder.
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use windows::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

#[derive(Serialize, Deserialize)]
struct Transaction {
    parent: u32,
    executable: PathBuf,
    version: String,
}
/// The installation UI. The release gate's runtime-e2e fixture asks for `/S`
/// so the installer never puts a window on the owner's screen; a product
/// update keeps the passive progress window.
fn installer_mode(silent: bool) -> &'static str {
    if silent { "/S" } else { "/P" }
}

#[cfg(feature = "runtime-e2e")]
fn silent_install() -> bool {
    std::env::var("HUB_E2E_SILENT_INSTALL").is_ok_and(|value| value == "1")
}

#[cfg(not(feature = "runtime-e2e"))]
fn silent_install() -> bool {
    false
}

const SWITCH: &str = "--yappers-update-helper";
const READY: &str = "--yappers-update-ready";
const HELPER: &str = "yappers-update-helper.exe";

/// Where the helper runs from in an update's cache `root`: beside the backup of the install, never
/// inside it, so restoring the backup over the install folder brings no helper along.
fn helper_path(root: &Path) -> PathBuf {
    root.join(HELPER)
}

/// Whether `helper`, the running helper's resolved path, is the one staged in `root` (resolved).
fn helper_staged_in(helper: &Path, root: &Path) -> bool {
    helper == helper_path(root) && root.join("backup").is_dir()
}

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(std::io::Error::other("Install contains a symbolic link"));
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &destination.join(entry.file_name()))?;
        } else if kind.is_file() {
            fs::copy(entry.path(), destination.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// Update attempts kept in the cache: the newest two, finished or not. An attempt that failed
/// before its helper wrote `result.json` -- a stage error, a helper that could not start -- is
/// pruned as a finished one is, so no install backup stays forever (code review P5 #8). The
/// attempt in flight is always the newest.
const KEPT_ATTEMPTS: usize = 2;

fn prune_attempts(cache: &Path) {
    let Ok(cache) = cache.canonicalize() else {
        return;
    };
    let Ok(entries) = fs::read_dir(&cache) else {
        return;
    };
    let mut attempts: Vec<(u128, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            if !e.file_type().ok()?.is_dir() {
                return None;
            }
            let id = e.file_name().to_str()?.parse::<u128>().ok()?;
            let path = e.path().canonicalize().ok()?;
            path.starts_with(&cache).then_some((id, path))
        })
        .collect();
    attempts.sort();
    for (_, path) in attempts
        .iter()
        .take(attempts.len().saturating_sub(KEPT_ATTEMPTS))
    {
        // Resolved absolute paths are checked against this app's explicitly named cache root.
        let _ = fs::remove_dir_all(path);
    }
}

/// The failure an earlier update left, told once: it is read and removed on the first ask of
/// this process, and every later ask of the process answers the same.
fn take_last_failure(cache: &Path, start: Start) -> Option<String> {
    static TOLD: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TOLD.get_or_init(|| started_failure(cache, start)).clone()
}

/// How this process started, which decides what it tells of an earlier update.
#[derive(Clone, Copy)]
enum Start {
    Normal,
    /// The app the helper restored after a failed attempt (`--yappers-update-failed`).
    Restored,
    /// The new version the helper started to acknowledge its install ([`READY`]).
    Ready,
}

/// What this start tells of an earlier update; it removes any record it finds.
/// - The restored app takes the helper's record, so the next update's new version never finds
///   it, and tells the failure even when the helper could not record it.
/// - A new version tells none: the helper records a failure only once that version is dead or
///   never ran, and the restored app or a normal start, which every update begins from, told
///   any earlier one. A record found then is stale.
fn started_failure(cache: &Path, start: Start) -> Option<String> {
    let failure = read_and_clear_failure(cache);
    match start {
        Start::Normal => failure,
        Start::Restored => failure.or_else(|| Some("update_installer".into())),
        Start::Ready => None,
    }
}

fn read_and_clear_failure(cache: &Path) -> Option<String> {
    let path = cache.join("last-failure");
    let failure = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    Some(failure)
}

pub fn stage(app: &AppHandle, bytes: &[u8], version: &str) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|_| "update_disk")?;
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|_| "update_disk")?
        .join("app-updates");
    prune_attempts(&cache);
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "update_disk")?
        .as_nanos();
    let root = cache.join(id.to_string());
    fs::create_dir_all(&root).map_err(|_| "update_disk")?;
    let staged = stage_in(app, &root, executable, bytes, version);
    if staged.is_err() {
        // A stage that failed leaves no backup or installer behind (code review P5 #8).
        let _ = fs::remove_dir_all(&root);
    }
    staged
}

fn stage_in(
    app: &AppHandle,
    root: &Path,
    executable: PathBuf,
    bytes: &[u8],
    version: &str,
) -> Result<(), String> {
    // Everything that can fail before handoff is done while the current app is still running.
    copy_tree(
        executable.parent().ok_or("update_disk")?,
        &root.join("backup"),
    )
    .map_err(|_| "update_disk")?;
    let staged_helper = helper_path(root);
    fs::copy(&executable, &staged_helper).map_err(|_| "update_disk")?;
    let mut file = fs::File::create(root.join("installer.exe")).map_err(|_| "update_disk")?;
    use std::io::Write;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "update_disk")?;
    // The helper opens the staged installer with read sharing only; release this write handle
    // first or its open fails with a sharing violation before it can write helper.ready.
    drop(file);
    let transaction = Transaction {
        parent: std::process::id(),
        executable,
        version: version.into(),
    };
    fs::write(
        root.join("transaction.json"),
        serde_json::to_vec(&transaction).map_err(|_| "update_invalid")?,
    )
    .map_err(|_| "update_disk")?;
    // The installer's hash goes to the helper on its command line, never through the
    // user-writable cache folder (L17).
    let mut helper = Command::new(staged_helper)
        .arg(SWITCH)
        .arg(root)
        .arg(blake3::hash(bytes).to_hex().as_str())
        .spawn()
        .map_err(|_| "update_installer")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("helper.ready").is_file() {
        if helper.try_wait().map_err(|_| "update_installer")?.is_some() || Instant::now() > deadline
        {
            let _ = helper.kill();
            return Err("update_installer".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    crate::recovery_clipboard::clear_now();
    app.exit(0);
    Ok(())
}

pub fn handle_helper() -> bool {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_none_or(|a| a != SWITCH) {
        return false;
    }
    if let (Some(root), Some(hash)) = (args.get(2), args.get(3).and_then(|hash| hash.to_str()))
        && let Err(error) = run_helper(Path::new(root), hash)
    {
        let _ = fs::write(Path::new(root).join("helper-error.txt"), error.to_string());
    }
    true
}

/// FILE_SHARE_READ alone: while the returned handle is open, nobody can write, rename or
/// delete the file, and the installer can still be started from it.
const SHARE_READ_ONLY: u32 = 0x1;

/// Opens the staged installer so it cannot change any more, and checks its bytes are the ones
/// the app verified (`expected_hash`). Hold the file until the installer has run (L17).
fn open_verified_installer(path: &Path, expected_hash: &str) -> std::io::Result<fs::File> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_ONLY)
        .open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if blake3::hash(&bytes).to_hex().as_str() != expected_hash {
        return Err(std::io::Error::other("Staged installer changed"));
    }
    Ok(file)
}

fn run_helper(root: &Path, installer_hash: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Reject direct invocation elsewhere; the helper and transaction must share this cache directory.
    let helper = std::env::current_exe()?.canonicalize()?;
    let root = root.canonicalize()?;
    if !helper_staged_in(&helper, &root) {
        return Err("Invalid updater helper location".into());
    }
    let transaction: Transaction =
        serde_json::from_slice(&fs::read(root.join("transaction.json"))?)?;
    let installer = root.join("installer.exe");
    // Checked before the app exits, so a changed file leaves the app running.
    drop(open_verified_installer(&installer, installer_hash)?);
    let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, transaction.parent)? };
    fs::write(root.join("helper.ready"), b"ready")?;
    let stopped = unsafe { WaitForSingleObject(parent, 30_000) };
    let _ = unsafe { CloseHandle(parent) };
    if stopped != WAIT_OBJECT_0 {
        return Err("Current app did not exit".into());
    }
    let install_dir = transaction
        .executable
        .parent()
        .ok_or("Invalid install directory")?;
    // Checked again right before it runs, and held so it cannot change in between. A failed
    // check takes the restore path below, so the old version starts again.
    let held = open_verified_installer(&installer, installer_hash);
    // No /R: this helper owns restart, including a startup health acknowledgment.
    let outcome = held.and_then(|_held| {
        Command::new(&installer)
            .args([installer_mode(silent_install()), "/UPDATE"])
            // NSIS requires its final /D= argument to remain unquoted, even for Program Files.
            .raw_arg(format!("/D={}", install_dir.display()))
            .status()
    });
    let marker = root.join("app.ready");
    let mut healthy = false;
    if outcome.is_ok_and(|s| s.success())
        && let Ok(mut candidate) = Command::new(&transaction.executable)
            .arg(READY)
            .arg(&marker)
            .spawn()
    {
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            if fs::read_to_string(&marker).is_ok_and(|v| v == transaction.version) {
                healthy = true;
                break;
            }
            if candidate.try_wait()?.is_some() || Instant::now() > deadline {
                let _ = candidate.kill();
                let _ = candidate.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let failure = root
        .parent()
        .ok_or("Missing cache root")?
        .join("last-failure");
    if healthy {
        let _ = fs::remove_file(&failure);
    } else {
        // Restore old files over a partial install; the account store is outside this directory.
        let _ = fs::write(&failure, b"update_installer");
        let restored = copy_tree(&root.join("backup"), install_dir).is_ok();
        let old_executable = if restored {
            transaction.executable.clone()
        } else {
            root.join("backup").join(
                transaction
                    .executable
                    .file_name()
                    .ok_or("Missing executable name")?,
            )
        };
        // Even if a full disk prevents copying back, the preserved version can run from backup.
        Command::new(old_executable)
            .arg("--yappers-update-failed")
            .spawn()?;
    }
    // Keep the transaction as recovery evidence until the next update prunes old completed attempts.
    fs::write(
        root.join("result.json"),
        serde_json::to_vec(
            &serde_json::json!({ "version": transaction.version, "healthy": healthy, "restored": !healthy }),
        )?,
    )?;
    Ok(())
}

pub fn configuration_ready(app: &AppHandle) -> Option<String> {
    let cache = app.path().app_cache_dir().ok()?.join("app-updates");
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "--yappers-update-failed") {
        return take_last_failure(&cache, Start::Restored);
    }
    let ready = args.get(1).is_some_and(|a| a == READY);
    if ready && let Some(path) = args.get(2).map(PathBuf::from) {
        // The parent directory must be an existing transaction below this app's cache.
        let parent = path.parent()?.canonicalize().ok()?;
        let resolved_cache = cache.canonicalize().ok()?;
        if path.file_name().is_some_and(|n| n == "app.ready")
            && parent.starts_with(&resolved_cache)
            && parent.join("transaction.json").is_file()
        {
            let _ = fs::write(path, app.package_info().version.to_string());
        }
    }
    prune_attempts(&cache);
    take_last_failure(&cache, if ready { Start::Ready } else { Start::Normal })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 18: the gate's fixture installs silently; a product update keeps its window.
    #[test]
    fn the_fixture_can_run_the_installer_without_a_window() {
        assert_eq!(installer_mode(true), "/S");
        assert_eq!(installer_mode(false), "/P");
    }

    /// Code review P5 #8: the newest two attempts stay, finished or not; older ones go, a failed
    /// one without `result.json` among them. A folder that is no attempt is left alone.
    #[test]
    fn pruning_keeps_the_newest_two_attempts_whatever_they_left() {
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path();
        for id in ["5", "40", "300", "1000"] {
            fs::create_dir_all(cache.join(id).join("backup")).unwrap();
        }
        fs::write(cache.join("300").join("result.json"), b"{}").unwrap();
        fs::create_dir_all(cache.join("notes")).unwrap();
        prune_attempts(cache);
        let mut left = fs::read_dir(cache)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        left.sort();
        assert_eq!(left, ["1000", "300", "notes"]);
    }

    /// Code review P5 #8: the update-failed notice is read once and its file removed.
    #[test]
    fn the_last_failure_is_told_once() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("last-failure"), b"update_installer").unwrap();
        assert_eq!(
            read_and_clear_failure(directory.path()).as_deref(),
            Some("update_installer")
        );
        assert!(!directory.path().join("last-failure").exists());
        assert_eq!(read_and_clear_failure(directory.path()), None);
    }

    /// Windows updater proof: the app the helper restored takes the failed attempt's record, so
    /// the next, successful update's new version reports no previous error.
    #[test]
    fn a_successful_update_after_a_restore_reports_no_previous_error() {
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path();
        // The failed attempt: the helper records the failure, then starts the restored app.
        fs::write(cache.join("last-failure"), b"update_installer").unwrap();
        assert_eq!(
            started_failure(cache, Start::Restored).as_deref(),
            Some("update_installer")
        );
        assert!(!cache.join("last-failure").exists());
        // The successful update: its new version starts with the ready switch.
        assert_eq!(started_failure(cache, Start::Ready), None);
        // A restored app tells the failure even when the helper could not record it.
        assert_eq!(
            started_failure(cache, Start::Restored).as_deref(),
            Some("update_installer")
        );
        // A record a new version still finds is stale: it is removed, not told.
        fs::write(cache.join("last-failure"), b"update_installer").unwrap();
        assert_eq!(started_failure(cache, Start::Ready), None);
        assert!(!cache.join("last-failure").exists());
        // A normal start tells a record it finds once.
        fs::write(cache.join("last-failure"), b"update_installer").unwrap();
        assert_eq!(
            started_failure(cache, Start::Normal).as_deref(),
            Some("update_installer")
        );
    }

    /// L17: the helper holds the installer it checked; it cannot be rewritten or replaced
    /// before it runs, it still runs, and a changed file is refused.
    #[test]
    fn a_held_installer_cannot_change_and_still_runs() {
        let directory = tempfile::tempdir().unwrap();
        let installer = directory.path().join("installer.exe");
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap();
        fs::copy(system.join("System32").join("whoami.exe"), &installer).unwrap();
        let hash = blake3::hash(&fs::read(&installer).unwrap())
            .to_hex()
            .to_string();
        let held = open_verified_installer(&installer, &hash).unwrap();
        assert!(fs::OpenOptions::new().write(true).open(&installer).is_err());
        assert!(fs::rename(&installer, directory.path().join("moved.exe")).is_err());
        assert!(fs::remove_file(&installer).is_err());
        let status = Command::new(&installer)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        drop(held);
        fs::write(&installer, b"something else").unwrap();
        assert!(open_verified_installer(&installer, &hash).is_err());
    }

    /// The helper is staged beside the backup: restoring the backup over the install folder
    /// brings back the installed files and nothing else.
    #[test]
    fn restoring_the_backup_leaves_no_helper_in_the_install() {
        let directory = tempfile::tempdir().unwrap();
        let install = directory.path().join("install");
        fs::create_dir_all(install.join("resources")).unwrap();
        fs::write(install.join("yappers.exe"), b"app").unwrap();
        fs::write(install.join("resources").join("data.bin"), b"data").unwrap();
        let root = directory.path().join("cache").join("1");
        copy_tree(&install, &root.join("backup")).unwrap();
        fs::copy(install.join("yappers.exe"), helper_path(&root)).unwrap();

        let resolved = root.canonicalize().unwrap();
        let helper = helper_path(&root).canonicalize().unwrap();
        assert!(helper_staged_in(&helper, &resolved));
        assert!(!helper_staged_in(
            &resolved.join("backup").join(HELPER),
            &resolved
        ));

        fs::remove_dir_all(&install).unwrap();
        copy_tree(&root.join("backup"), &install).unwrap();
        let mut restored = fs::read_dir(&install)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        restored.sort();
        assert_eq!(restored, ["resources", "yappers.exe"]);
    }
}

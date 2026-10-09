use std::{
    fs::{File, OpenOptions},
    path::Path,
    sync::Mutex,
};

use hub_store::{DataDir, StoreError};
use tauri::{Context, Runtime};

const DATA_DIR_SCOPE_HEX_LEN: usize = 24;
pub(crate) const STARTUP_LOCK_FILE: &str = ".hub.startup.lock";

pub(crate) struct StartupGuard {
    file: Mutex<Option<File>>,
    data_dir: std::path::PathBuf,
    store_notice: Option<crate::startup_notice_commands::StartupStoreNotice>,
    pub(crate) migration: Option<crate::data_migration::Migration>,
}

impl StartupGuard {
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }
    pub(crate) fn store_notice(
        &self,
    ) -> Option<crate::startup_notice_commands::StartupStoreNotice> {
        self.store_notice.clone()
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SingleInstanceError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("desktop startup lock failed")]
    StartupLock(#[source] std::io::Error),
}

pub(crate) fn prepare_context<R: Runtime>(
    context: &mut Context<R>,
) -> Result<StartupGuard, SingleInstanceError> {
    #[cfg(windows)]
    for variable in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(variable) {
            let base = std::path::PathBuf::from(base);
            let _ = crate::data_migration::migrate(
                &base.join(crate::data_migration::LEGACY_IDENTIFIER),
                &base.join("io.yappers.app"),
            );
        }
    }
    let preferred = crate::data_migration::default_store_path();
    let legacy = preferred
        .as_ref()
        .and_then(|path| path.parent().and_then(Path::parent))
        .map(|base| base.join("IrohHub"));
    // Save the canonical legacy path before renaming it: the old WebView identifier
    // includes its hash. Explicit paths stay explicit, including their browser profile.
    let legacy_canonical = legacy.as_ref().and_then(|path| {
        std::fs::canonicalize(path).ok().or_else(|| {
            path.parent()
                .and_then(|base| std::fs::canonicalize(base).ok())
                .map(|base| base.join("IrohHub"))
        })
    });
    let mut migration = legacy
        .as_ref()
        .zip(preferred.as_ref())
        .map(|(old, new)| crate::data_migration::migrate(old, new));
    let resolved =
        DataDir::resolve_with_notice(migration.as_ref().map(|migration| migration.path.as_path()))
            .inspect_err(|_| {
                if let Some(migration) = migration.as_mut() {
                    migration.rollback();
                }
            })?;
    let data_dir = resolved.data_dir.clone();
    let mut guard = acquire_startup_lock(&data_dir).inspect_err(|_| {
        if let Some(migration) = migration.as_mut() {
            migration.rollback();
        }
    })?;
    guard.store_notice =
        crate::startup_notice_commands::StartupStoreNotice::from_resolution(&resolved);
    guard.migration = migration;
    let base_identifier = context.config().identifier.clone();
    let identifier = scoped_identifier(&base_identifier, data_dir.path());
    #[cfg(windows)]
    {
        let old_identifier = scoped_identifier(
            crate::data_migration::LEGACY_IDENTIFIER,
            legacy_canonical.as_deref().unwrap_or(data_dir.path()),
        );
        // Tauri's runtime uses the scoped identifier for all three paths. On Windows
        // config/data both use Roaming, local data (including WebView2) uses Local.
        for variable in ["APPDATA", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(variable) {
                let base = std::path::PathBuf::from(base);
                let browser = crate::data_migration::migrate(
                    &base.join(&old_identifier),
                    &base.join(&identifier),
                );
                if variable == "LOCALAPPDATA" {
                    for window in &mut context.config_mut().app.windows {
                        window.data_directory = Some(browser.path.clone());
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = legacy_canonical;
    // The store keeps its path here, so only the browser profile follows the new identifier.
    // The move runs before any WebView exists and never while a Hub has the store open.
    #[cfg(target_os = "linux")]
    if let Some((old, new)) = crate::data_migration::linux_profile_paths(
        std::env::var_os("XDG_DATA_HOME").as_deref().map(Path::new),
        std::env::var_os("HOME").as_deref().map(Path::new),
        &scoped_identifier(crate::data_migration::LEGACY_IDENTIFIER, data_dir.path()),
        &identifier,
    ) {
        // A profile that could not move stays in use where it is, so no fresh profile appears
        // in the new place and a later launch retries the move.
        let profile = crate::data_migration::migrate_profile(&old, &new, data_dir.path());
        for window in &mut context.config_mut().app.windows {
            window.data_directory = Some(profile.path.clone());
        }
    }
    // WebKit keys the default data store by the bundle identifier, the unscoped one, and
    // cannot be pointed elsewhere: a profile that could not move stays behind untouched.
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let (old, new) =
            crate::data_migration::macos_profile_paths(Path::new(&home), &base_identifier);
        let _ = crate::data_migration::migrate_profile(&old, &new, data_dir.path());
    }
    context.config_mut().identifier = identifier;
    Ok(guard)
}

fn acquire_startup_lock(data_dir: &DataDir) -> Result<StartupGuard, SingleInstanceError> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(data_dir.path().join(STARTUP_LOCK_FILE))
        .map_err(SingleInstanceError::StartupLock)?;
    file.lock().map_err(SingleInstanceError::StartupLock)?;
    Ok(StartupGuard {
        file: Mutex::new(Some(file)),
        data_dir: data_dir.path().to_path_buf(),
        store_notice: None,
        migration: None,
    })
}

/// Releases the startup lock; a start whose data folder could not be prepared holds none.
pub(crate) fn release_startup_guard(app: &tauri::AppHandle) {
    use tauri::Manager;

    if let Some(guard) = app.try_state::<StartupGuard>() {
        let _ = guard.file.lock().map(|mut file| file.take());
    }
}

fn scoped_identifier(base_identifier: &str, canonical_data_dir: &Path) -> String {
    let digest = blake3::hash(&canonical_path_bytes(canonical_data_dir));
    let hex = digest.to_hex();
    format!(
        "{base_identifier}.d{}",
        &hex.as_str()[..DATA_DIR_SCOPE_HEX_LEN]
    )
}

/// The identifier the build was configured with: `identifier` without the suffix
/// [`scoped_identifier`] gave it, else `identifier` as it is. Windows attributes a toast to the
/// identifier the installer put on the Start menu shortcut, which is the configured one.
#[cfg(any(windows, test))]
pub(crate) fn unscoped_identifier(identifier: &str) -> &str {
    match identifier.rsplit_once(".d") {
        Some((base, suffix))
            if suffix.len() == DATA_DIR_SCOPE_HEX_LEN
                && suffix
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            base
        }
        _ => identifier,
    }
}

#[cfg(windows)]
fn canonical_path_bytes(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(not(windows))]
fn canonical_path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_encoded_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    use super::*;

    const BASE_IDENTIFIER: &str = "computer.iroh.hub";
    #[test]
    fn startup_guard_keeps_the_same_canonical_path_for_the_later_store_open() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(root.path())).unwrap();
        let guard = acquire_startup_lock(&data_dir).unwrap();
        assert_eq!(guard.data_dir(), data_dir.path());
        let later = DataDir::resolve(Some(guard.data_dir())).unwrap();
        assert_eq!(later, data_dir);
        assert!(guard.store_notice().is_none());
    }
    const CHILD_ENV: &str = "HUB_SINGLE_INSTANCE_LOCK_CHILD";
    const ATTEMPT_MARKER_ENV: &str = "HUB_SINGLE_INSTANCE_ATTEMPT_MARKER";
    const ACQUIRED_MARKER_ENV: &str = "HUB_SINGLE_INSTANCE_ACQUIRED_MARKER";

    #[test]
    fn same_canonical_path_has_same_identifier() {
        let temp = tempfile::tempdir().unwrap();
        let direct = DataDir::resolve(Some(temp.path())).unwrap();
        let equivalent = DataDir::resolve(Some(&temp.path().join("."))).unwrap();

        assert_eq!(
            scoped_identifier(BASE_IDENTIFIER, direct.path()),
            scoped_identifier(BASE_IDENTIFIER, equivalent.path())
        );
    }

    #[test]
    fn distinct_directories_have_distinct_identifiers() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let first = DataDir::resolve(Some(first.path())).unwrap();
        let second = DataDir::resolve(Some(second.path())).unwrap();

        assert_ne!(
            scoped_identifier(BASE_IDENTIFIER, first.path()),
            scoped_identifier(BASE_IDENTIFIER, second.path())
        );
    }

    #[test]
    fn identifier_does_not_expose_full_path_or_path_components() {
        let temp = tempfile::Builder::new()
            .prefix("super-secret-hub-account")
            .tempdir()
            .unwrap();
        let data_dir = DataDir::resolve(Some(temp.path())).unwrap();
        let identifier = scoped_identifier(BASE_IDENTIFIER, data_dir.path());
        let canonical_path = data_dir.path().to_string_lossy();

        assert!(!identifier.contains(canonical_path.as_ref()));
        assert!(!identifier.contains("super-secret-hub-account"));
    }

    #[test]
    fn identifier_keeps_base_prefix_and_has_bounded_valid_suffix() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(temp.path())).unwrap();
        let identifier = scoped_identifier(BASE_IDENTIFIER, data_dir.path());
        let suffix = identifier
            .strip_prefix(&format!("{BASE_IDENTIFIER}.d"))
            .unwrap();

        assert_eq!(suffix.len(), DATA_DIR_SCOPE_HEX_LEN);
        assert!(suffix.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(suffix.bytes().all(|byte| !byte.is_ascii_uppercase()));
        assert_eq!(
            identifier.len(),
            BASE_IDENTIFIER.len() + 2 + DATA_DIR_SCOPE_HEX_LEN
        );
        assert!(
            identifier
                .bytes()
                .all(|byte| { byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.') })
        );
    }

    #[test]
    fn the_configured_identifier_comes_back_from_the_scoped_one() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(temp.path())).unwrap();
        let scoped = scoped_identifier(BASE_IDENTIFIER, data_dir.path());

        assert_ne!(scoped, BASE_IDENTIFIER);
        assert_eq!(unscoped_identifier(&scoped), BASE_IDENTIFIER);
        assert_eq!(unscoped_identifier(BASE_IDENTIFIER), BASE_IDENTIFIER);
    }

    #[test]
    fn only_the_suffix_scoping_writes_is_taken_off() {
        let hex = "0123456789abcdef01234567";
        assert_eq!(hex.len(), DATA_DIR_SCOPE_HEX_LEN);
        assert_eq!(
            unscoped_identifier(&format!("{BASE_IDENTIFIER}.d{hex}")),
            BASE_IDENTIFIER
        );
        // Too short, too long, upper case or not hex: not what `scoped_identifier` writes.
        for suffix in [
            &hex[1..],
            "0123456789abcdef012345678",
            "0123456789ABCDEF01234567",
            "ghijklmnopqrstuvwxyzghij",
        ] {
            let identifier = format!("{BASE_IDENTIFIER}.d{suffix}");
            assert_eq!(unscoped_identifier(&identifier), identifier);
        }
        for identifier in ["computer.iroh.hub.dev", "d", ""] {
            assert_eq!(unscoped_identifier(identifier), identifier);
        }
    }

    #[test]
    fn startup_lock_child() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        let data_dir = DataDir::resolve(None).unwrap();
        fs::write(std::env::var_os(ATTEMPT_MARKER_ENV).unwrap(), b"attempt").unwrap();
        let _guard = acquire_startup_lock(&data_dir).unwrap();
        fs::write(std::env::var_os(ACQUIRED_MARKER_ENV).unwrap(), b"acquired").unwrap();
    }

    #[test]
    fn startup_lock_serializes_separate_processes() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(temp.path())).unwrap();
        let guard = acquire_startup_lock(&data_dir).unwrap();
        let attempt = temp.path().join("attempt.marker");
        let acquired = temp.path().join("acquired.marker");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("single_instance::tests::startup_lock_child")
            .arg("--exact")
            .env(hub_store::HUB_DATA_DIR_ENV, data_dir.path())
            .env(CHILD_ENV, "1")
            .env(ATTEMPT_MARKER_ENV, &attempt)
            .env(ACQUIRED_MARKER_ENV, &acquired)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        wait_for_file(&attempt);
        thread::sleep(Duration::from_millis(100));
        assert!(!acquired.exists());
        assert!(child.try_wait().unwrap().is_none());

        drop(guard);
        assert!(child.wait().unwrap().success());
        assert!(acquired.exists());
    }

    fn wait_for_file(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !path.exists() {
            assert!(
                Instant::now() < deadline,
                "child did not reach startup lock"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

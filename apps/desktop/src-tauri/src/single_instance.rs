use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_store::{DataDir, StoreError};
#[cfg(feature = "gui")]
use tauri::{Context, Runtime};

const DATA_DIR_SCOPE_HEX_LEN: usize = 24;
pub(crate) const STARTUP_LOCK_FILE: &str = ".hub.startup.lock";

pub(crate) struct StartupGuard {
    file: Mutex<Option<File>>,
    data_dir: PathBuf,
}

impl StartupGuard {
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SingleInstanceError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("desktop startup lock failed")]
    StartupLock(#[source] std::io::Error),
}

/// The desktop store folder. Windows keeps it beside the WebView data under the bundle
/// identifier (`%LOCALAPPDATA%\io.yappers.app\store`); an explicit `HUB_DATA_DIR` and the other
/// platforms take hub-store's own default.
pub(crate) fn default_store_path() -> Option<PathBuf> {
    if std::env::var_os(hub_store::HUB_DATA_DIR_ENV).is_some() {
        return None;
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("io.yappers.app").join("store"))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(feature = "gui")]
pub(crate) fn prepare_context<R: Runtime>(
    context: &mut Context<R>,
) -> Result<StartupGuard, SingleInstanceError> {
    let data_dir = DataDir::resolve(default_store_path().as_deref())?;
    let guard = acquire_startup_lock(&data_dir)?;
    crate::startup_recovery::record_startup_now_ms(hub_core::time::unix_now_ms_saturating());
    // Tauri's runtime uses the scoped identifier for all its paths, so every data folder gets a
    // WebView profile of its own. Explicit paths stay explicit, including their profile.
    let identifier = scoped_identifier(&context.config().identifier, data_dir.path());
    let window_profile = webview_profile_dir(&identifier);
    let store_profile = window_profile
        .clone()
        .or_else(|| webview_store_dir(&identifier));
    if let Some(profile) = &store_profile {
        crate::webview_profile::install(profile.clone());
        // Before any window exists, and only while this process holds the data folder's
        // lock: a pending Start fresh or wipe takes the profile with the data folder.
        crate::startup_recovery::prepare_webview_before_windows(data_dir.path(), Some(profile));
    }
    if let Some(profile) = window_profile {
        for window in &mut context.config_mut().app.windows {
            window.data_directory = Some(profile.clone());
        }
    }
    context.config_mut().identifier = identifier;
    Ok(guard)
}

/// The WebView profile, `<local data>/<scoped identifier>`. Windows: WebView2 under
/// `%LOCALAPPDATA%` (config and data use Roaming). Linux: WebKitGTK's data and cache base. macOS
/// has none: WKWebView keys its data store by the unscoped bundle identifier.
fn webview_profile_dir(identifier: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join(identifier))
    }
    #[cfg(target_os = "linux")]
    {
        linux_local_data_dir(
            std::env::var_os("XDG_DATA_HOME").as_deref().map(Path::new),
            std::env::var_os("HOME").as_deref().map(Path::new),
        )
        .map(|base| base.join(identifier))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = identifier;
        None
    }
}

/// macOS: WKWebView keys its default data store by the unscoped bundle identifier under
/// `~/Library/WebKit`; no window config can redirect it.
#[cfg(target_os = "macos")]
fn webview_store_dir(identifier: &str) -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join("Library")
            .join("WebKit")
            .join(unscoped_identifier(identifier))
    })
}

#[cfg(not(target_os = "macos"))]
fn webview_store_dir(_identifier: &str) -> Option<PathBuf> {
    None
}

/// Linux local data follows the `dirs` crate: an absolute `XDG_DATA_HOME`, else
/// `$HOME/.local/share`.
#[cfg(any(target_os = "linux", test))]
fn linux_local_data_dir(xdg_data_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    match xdg_data_home.filter(|path| path.is_absolute()) {
        Some(base) => Some(base.to_owned()),
        None => Some(
            home.filter(|path| path.is_absolute())?
                .join(".local")
                .join("share"),
        ),
    }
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
    })
}

#[cfg(feature = "gui")]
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
#[cfg(any(windows, target_os = "macos", test))]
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

    const BASE_IDENTIFIER: &str = "io.yappers.app";
    #[test]
    fn startup_guard_keeps_the_same_canonical_path_for_the_later_store_open() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(root.path())).unwrap();
        let guard = acquire_startup_lock(&data_dir).unwrap();
        assert_eq!(guard.data_dir(), data_dir.path());
        let later = DataDir::resolve(Some(guard.data_dir())).unwrap();
        assert_eq!(later, data_dir);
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
        for identifier in ["io.yappers.app.dev", "d", ""] {
            assert_eq!(unscoped_identifier(identifier), identifier);
        }
    }

    #[test]
    fn linux_profiles_sit_under_xdg_data_home_else_local_share() {
        let root = tempfile::tempdir().unwrap();
        let xdg = root.path().join("xdg");
        let home = root.path().join("home");
        assert_eq!(
            linux_local_data_dir(Some(&xdg), Some(&home)),
            Some(xdg.clone())
        );
        let share = home.join(".local").join("share");
        assert_eq!(linux_local_data_dir(None, Some(&home)), Some(share.clone()));
        let relative = Path::new("relative");
        assert_eq!(
            linux_local_data_dir(Some(relative), Some(&home)),
            Some(share)
        );
        assert_eq!(linux_local_data_dir(Some(relative), Some(relative)), None);
        assert_eq!(linux_local_data_dir(None, None), None);
    }

    #[test]
    fn startup_lock_child() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        let temporary = std::env::var_os(hub_store::HUB_DATA_DIR_ENV)
            .expect("child fixture requires its temporary data directory");
        let data_dir = DataDir::resolve(Some(Path::new(&temporary))).unwrap();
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

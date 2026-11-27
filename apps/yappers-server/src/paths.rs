//! Where the server keeps its config and data.
//!
//! - **Linux:** `$XDG_CONFIG_HOME/yappers-server` (`~/.config/yappers-server`) and
//!   `$XDG_DATA_HOME/yappers-server` (`~/.local/share/yappers-server`).
//! - **macOS:** `~/Library/Application Support/yappers-server/{config,data}`.
//! - **Windows:** `%APPDATA%\yappers-server` and `%LOCALAPPDATA%\yappers-server\data`.
//! - **Overrides** (Docker, systemd): `YAPPERS_SERVER_CONFIG_DIR`, `YAPPERS_SERVER_DATA_DIR`, or
//!   the `--config-dir` / `--data-dir` flags, which win over both.
//!
//! The config folder holds the server key file, `server.json` and the control address; the
//! data folder holds the account's encrypted store and the bot packages. They are kept apart so
//! the key never sits beside the data it opens.
use std::path::{Path, PathBuf};

pub const CONFIG_DIR_ENV: &str = "YAPPERS_SERVER_CONFIG_DIR";
pub const DATA_DIR_ENV: &str = "YAPPERS_SERVER_DATA_DIR";
const APP: &str = "yappers-server";

#[derive(Clone, Debug)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Paths {
    /// The flags first, then the environment, then the platform's defaults.
    pub fn resolve(config: Option<PathBuf>, data: Option<PathBuf>) -> Result<Self, String> {
        Self::resolve_with(config, data, |name| std::env::var_os(name))
    }

    pub fn resolve_with(
        config: Option<PathBuf>,
        data: Option<PathBuf>,
        env: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<Self, String> {
        let from_env = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let config = match config.or_else(|| from_env(CONFIG_DIR_ENV)) {
            Some(path) => path,
            None => default_config(&env)?,
        };
        let data = match data.or_else(|| from_env(DATA_DIR_ENV)) {
            Some(path) => path,
            None => default_data(&env)?,
        };
        if same_or_inside(&config, &data) || same_or_inside(&data, &config) {
            return Err(
                "the config and data folders must be separate (the key file never sits beside \
                 the data)"
                    .into(),
            );
        }
        Ok(Self { config, data })
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("server.json")
    }

    pub fn key_file(&self) -> PathBuf {
        self.config.join("server.key")
    }

    pub fn control_file(&self) -> PathBuf {
        self.config.join("control.json")
    }

    /// The installed bot packages, `bots/packages/<name>`: beside `bots/sdk-js` and
    /// `bots/sdk-py`, the same layout as the repository's `bots/examples/<name>`, so a package
    /// that imports `../../sdk-js/yappers-bot.mjs` finds the SDK the server ships.
    pub fn packages_dir(&self) -> PathBuf {
        self.data.join("bots").join("packages")
    }

    pub fn sdk_root(&self) -> PathBuf {
        self.data.join("bots")
    }

    pub fn account_dir(&self) -> PathBuf {
        self.data.join("account")
    }
}

fn same_or_inside(path: &Path, base: &Path) -> bool {
    path.starts_with(base)
}

fn home(env: &impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    env(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("no home folder; set {CONFIG_DIR_ENV} and {DATA_DIR_ENV}"))
}

fn default_config(env: &impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    if cfg!(windows) {
        return env("APPDATA")
            .map(|base| PathBuf::from(base).join(APP))
            .ok_or_else(|| format!("no APPDATA; set {CONFIG_DIR_ENV}"));
    }
    if cfg!(target_os = "macos") {
        return Ok(home(env)?
            .join("Library/Application Support")
            .join(APP)
            .join("config"));
    }
    Ok(match env("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(base) => PathBuf::from(base).join(APP),
        None => home(env)?.join(".config").join(APP),
    })
}

fn default_data(env: &impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    if cfg!(windows) {
        return env("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join(APP).join("data"))
            .ok_or_else(|| format!("no LOCALAPPDATA; set {DATA_DIR_ENV}"));
    }
    if cfg!(target_os = "macos") {
        return Ok(home(env)?
            .join("Library/Application Support")
            .join(APP)
            .join("data"));
    }
    Ok(match env("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(base) => PathBuf::from(base).join(APP),
        None => home(env)?.join(".local/share").join(APP),
    })
}

/// Creates `path` private to the server user (0700 on Unix); a symlink is refused.
pub fn private_directory(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err(format!("{} must not be a symlink", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Writes `bytes` to `path` atomically, private to the server user (0600 on Unix).
pub fn private_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let temp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn flags_win_over_the_environment_which_wins_over_defaults() {
        let vars = env(&[
            (CONFIG_DIR_ENV, "/env/config"),
            (DATA_DIR_ENV, "/env/data"),
            ("HOME", "/home/op"),
            ("APPDATA", "C:/a"),
            ("LOCALAPPDATA", "C:/l"),
        ]);
        let paths = Paths::resolve_with(Some("/flag/config".into()), None, &vars).unwrap();
        assert_eq!(paths.config, PathBuf::from("/flag/config"));
        assert_eq!(paths.data, PathBuf::from("/env/data"));
        let defaults = Paths::resolve_with(
            None,
            None,
            env(&[
                ("HOME", "/home/op"),
                ("APPDATA", "C:/a"),
                ("LOCALAPPDATA", "C:/l"),
            ]),
        )
        .unwrap();
        assert_ne!(defaults.config, defaults.data);
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert_eq!(
                defaults.config,
                PathBuf::from("/home/op/.config/yappers-server")
            );
            assert_eq!(
                defaults.data,
                PathBuf::from("/home/op/.local/share/yappers-server")
            );
        }
    }

    #[test]
    fn the_key_folder_may_not_hold_or_sit_in_the_data() {
        let nested =
            Paths::resolve_with(Some("/srv/y".into()), Some("/srv/y/data".into()), env(&[]));
        assert!(nested.is_err());
        let same = Paths::resolve_with(Some("/srv/y".into()), Some("/srv/y".into()), env(&[]));
        assert!(same.is_err());
    }
}

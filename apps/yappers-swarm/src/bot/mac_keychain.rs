//! A swarm-only dedicated keychain file for a bot on macOS.
//!
//! A bot the orchestrator starts over ssh cannot reach the login keychain ("User interaction
//! is not allowed"), yet a device that joins by pairing or comes back through a restore keeps
//! its keys in the OS keystore. When the host's env sets `HUB_SWARM_MAC_KEYCHAIN` (a path) and
//! `HUB_SWARM_MAC_KEYCHAIN_PASSWORD`, the bot makes that keychain file when it is missing,
//! unlocks it with no auto-lock, and puts it first in the user's search list and as the
//! default keychain, which is where the app's login-keychain code adds, reads and deletes its
//! items (`hub_crypto::vault::macos_keychain`). The product code is untouched; without the
//! variables nothing here runs. Everywhere but macOS, the variables are ignored.

use std::path::PathBuf;

/// The keychain file and its password the host env names, if both are set.
fn requested() -> Option<(PathBuf, String)> {
    let path = std::env::var_os("HUB_SWARM_MAC_KEYCHAIN").filter(|path| !path.is_empty())?;
    let password = std::env::var("HUB_SWARM_MAC_KEYCHAIN_PASSWORD").ok()?;
    Some((expand_home(&path.to_string_lossy()), password))
}

/// `~/rest` with the home directory filled in (the host file's paths are written that way).
fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map_or_else(
            || PathBuf::from(path),
            |home| PathBuf::from(home).join(rest),
        ),
        None => PathBuf::from(path),
    }
}

#[cfg(any(target_os = "macos", test))]
/// The quoted paths `security list-keychains` / `default-keychain` print, one per line.
fn quoted_paths(output: &str) -> Vec<String> {
    output
        .lines()
        .map(|line| line.trim().trim_matches('"').to_owned())
        .filter(|line| !line.is_empty())
        .collect()
}

#[cfg(target_os = "macos")]
/// Whether two keychain paths name the same file (`security` prints it resolved, e.g. under
/// `/private`, while the env may not).
fn same_file(a: &str, b: &std::path::Path) -> bool {
    let b = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    std::fs::canonicalize(a).unwrap_or_else(|_| PathBuf::from(a)) == b
}

#[cfg(target_os = "macos")]
fn security(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("/usr/bin/security")
        .args(args)
        .output()
        .map_err(|error| format!("security {}: {error}", args.first().unwrap_or(&"")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "security {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Makes, unlocks and selects the dedicated keychain when the env asks for it. `Ok(false)`:
/// not asked for (or not macOS).
pub(super) fn prepare() -> Result<bool, String> {
    let Some((path, password)) = requested() else {
        return Ok(false);
    };
    prepare_at(&path, &password)
}

#[cfg(not(target_os = "macos"))]
fn prepare_at(_path: &std::path::Path, _password: &str) -> Result<bool, String> {
    Ok(false)
}

#[cfg(target_os = "macos")]
fn prepare_at(path: &std::path::Path, password: &str) -> Result<bool, String> {
    let file = path.to_string_lossy().into_owned();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("keychain folder: {error}"))?;
    }
    if !path.exists() {
        // Several bots of one host start together: a loser of the race finds the file made.
        if let Err(error) = security(&["create-keychain", "-p", password, &file])
            && !path.exists()
        {
            return Err(error);
        }
    }
    // Unlock first: a locked keychain (after the host slept) refuses its settings.
    security(&["unlock-keychain", "-p", password, &file])?;
    // No `-l` / `-u`: it never locks on sleep or on a timeout during a run.
    security(&["set-keychain-settings", &file])?;
    let listed = quoted_paths(&security(&["list-keychains", "-d", "user"])?);
    if !listed.first().is_some_and(|first| same_file(first, path)) {
        let mut order = vec![file.clone()];
        order.extend(listed.into_iter().filter(|held| !same_file(held, path)));
        let mut args = vec!["list-keychains", "-d", "user", "-s"];
        args.extend(order.iter().map(String::as_str));
        security(&args)?;
    }
    let default = quoted_paths(&security(&["default-keychain", "-d", "user"])?);
    if !default.first().is_some_and(|held| same_file(held, path)) {
        security(&["default-keychain", "-d", "user", "-s", &file])?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_security_listing_reads_as_paths() {
        let listing = "    \"/Users/a/k.keychain-db\"\n    \"/Users/a/Library/Keychains/login.keychain-db\"\n";
        assert_eq!(
            quoted_paths(listing),
            [
                "/Users/a/k.keychain-db",
                "/Users/a/Library/Keychains/login.keychain-db"
            ]
        );
    }

    #[test]
    fn a_home_relative_path_is_filled_in() {
        assert_eq!(expand_home("/abs/k"), PathBuf::from("/abs/k"));
        assert!(!expand_home("~/k").starts_with("~"));
    }
}

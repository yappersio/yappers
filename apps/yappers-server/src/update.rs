//! `yappers-server update [--check]`: the self-update from GitHub releases.
//!
//! SEAM: the update itself (release check, download, detached signature check against the
//! compiled-in public key, atomic swap keeping the previous binary) lives in the
//! `hub-self-update` crate (a parallel lane). Until it lands this answers what it would do.

/// The running version, as `version` prints it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn run(check: bool) -> Result<String, String> {
    let _ = check;
    Err(format!(
        "yappers-server {VERSION}: self-update is not available in this build yet; \
         install the newest release with the install script"
    ))
}

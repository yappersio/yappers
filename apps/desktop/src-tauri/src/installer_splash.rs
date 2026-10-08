//! The installer records a generation beside its executable. The app acknowledges
//! it in the selected store, so each install/update gets one optional introduction.
use std::{fs, path::Path};

pub(crate) fn pending_script(data_dir: Option<&Path>) -> Option<String> {
    let data_dir = data_dir?;
    let executable = std::env::current_exe().ok()?;
    let generation =
        fs::read_to_string(executable.parent()?.join(".yappers-install-generation")).ok()?;
    let seen = data_dir.join(".yappers-last-install");
    if fs::read_to_string(&seen).ok().as_deref() == Some(generation.as_str()) {
        return None;
    }
    if let Err(error) = fs::write(seen, &generation) {
        tracing::warn!(%error, "Yappers install introduction could not be acknowledged");
    }
    Some(format!(
        "(() => {{ const SVG = {}; const CSS = {}; {} }})();",
        serde_json::to_string(include_str!("../installer/logo-motion.svg")).ok()?,
        serde_json::to_string(&format!(
            "{}\n{}",
            include_str!("../installer/logo-motion.css"),
            include_str!("../installer/splash.css")
        ))
        .ok()?,
        include_str!("../installer/splash.js")
    ))
}

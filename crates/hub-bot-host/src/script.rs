//! The bot runtime: scripts the operator adds run as child processes that speak the bot
//! protocol (`docs/bots.md`) and act as the server's account.
pub mod events;
pub mod host;
pub mod package;
pub mod protocol;
pub mod rate;
pub mod supervisor;

use crate::config::Bot;
use std::path::{Path, PathBuf};

/// How a script runs: `.js`/`.mjs`/`.cjs` with node, `.py` with Python, anything else as is.
pub fn command_for_script(script: &Path) -> Result<(String, Vec<String>, PathBuf), String> {
    let script = script
        .canonicalize()
        .map_err(|e| format!("{}: {e}", script.display()))?;
    if !script.is_file() {
        return Err(format!("{} is not a file", script.display()));
    }
    let dir = script.parent().map(Path::to_path_buf).unwrap_or_default();
    let file = script.display().to_string();
    let extension = script
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    Ok(match extension.as_deref() {
        Some("js" | "mjs" | "cjs") => ("node".into(), vec![file], dir),
        Some("py") => (package::Runtime::Python.program().into(), vec![file], dir),
        _ => (file, Vec::new(), dir),
    })
}

/// The SDKs this release ships, written beside the packages (see [`crate::paths::Paths::packages_dir`]).
const SDK_JS: &str = include_str!("../../../../bots/sdk-js/yappers-bot.mjs");
const SDK_JS_TYPES: &str = include_str!("../../../../bots/sdk-js/yappers-bot.d.ts");
const SDK_PY: &str = include_str!("../../../../bots/sdk-py/yappers_bot.py");

/// Writes the shipped SDKs to `root/sdk-js` and `root/sdk-py`, replacing older copies.
pub fn write_sdks(root: &Path) -> Result<(), String> {
    for (dir, file, text) in [
        ("sdk-js", "yappers-bot.mjs", SDK_JS),
        ("sdk-js", "yappers-bot.d.ts", SDK_JS_TYPES),
        ("sdk-py", "yappers_bot.py", SDK_PY),
    ] {
        let dir = root.join(dir);
        crate::paths::private_directory(&dir)?;
        crate::paths::private_write(&dir.join(file), text.as_bytes())?;
    }
    Ok(())
}

/// A configured bot's start spec.
pub fn spec(name: &str, bot: &Bot) -> supervisor::Spec {
    supervisor::Spec {
        name: name.to_owned(),
        program: bot.program.clone(),
        args: bot.args.clone(),
        dir: PathBuf::from(&bot.dir),
        env: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_run_with_their_runtime() {
        let root = tempfile::tempdir().unwrap();
        for (name, program) in [
            ("a.mjs", "node"),
            ("b.js", "node"),
            ("c.py", package::Runtime::Python.program()),
        ] {
            let path = root.path().join(name);
            std::fs::write(&path, "").unwrap();
            let (got, args, dir) = command_for_script(&path).unwrap();
            assert_eq!(got, program);
            assert_eq!(args.len(), 1);
            assert_eq!(dir, root.path().canonicalize().unwrap());
        }
        let binary = root.path().join("bot");
        std::fs::write(&binary, "").unwrap();
        let (got, args, _) = command_for_script(&binary).unwrap();
        assert!(got.ends_with("bot") && args.is_empty());
        assert!(command_for_script(&root.path().join("missing.py")).is_err());
    }
}

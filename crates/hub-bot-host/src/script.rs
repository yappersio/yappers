//! A bot's script: where it came from, how it runs, and the SDKs it finds beside it.
use crate::files::{private_directory, private_write};
use crate::package;
use crate::supervisor;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where a bot's code came from, and what it was pinned to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScriptSource {
    /// A script path the operator manages (`--script`).
    Script { path: String },
    /// A package (`--from`): the source as given and its pin (a GitHub commit sha, or the
    /// zip's or folder's sha256).
    Package { from: String, pin: String },
}

/// How a bot's script runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptConfig {
    pub source: ScriptSource,
    /// The program and its arguments, resolved when the script was set.
    pub program: String,
    pub args: Vec<String>,
    /// The folder it runs in; its only working folder.
    pub dir: String,
}

impl ScriptConfig {
    pub fn spec(&self, bot: &str) -> supervisor::Spec {
        supervisor::Spec {
            name: bot.to_owned(),
            program: self.program.clone(),
            args: self.args.clone(),
            dir: PathBuf::from(&self.dir),
            env: Vec::new(),
            tmp: None,
            bots_dir: None,
            config_dir: None,
        }
    }
}

/// How a script file runs: `.js`/`.mjs`/`.cjs` with node, `.py` with Python, anything else as is.
pub fn for_script_file(script: &Path) -> Result<ScriptConfig, String> {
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
    // Only a script its runtime runs: never an executable, whatever names it.
    let program = match extension.as_deref() {
        Some("js" | "mjs" | "cjs") => "node".to_owned(),
        Some("py") => package::Runtime::Python.program().to_owned(),
        _ => {
            return Err(format!(
                "{} is not a .js, .mjs, .cjs or .py script",
                script.display()
            ));
        }
    };
    let args = vec![file.clone()];
    Ok(ScriptConfig {
        source: ScriptSource::Script { path: file },
        program,
        args,
        dir: dir.display().to_string(),
    })
}

/// How an installed package in `dir` runs.
pub fn for_package(
    dir: &Path,
    manifest: &package::Manifest,
    from: &str,
    pin: &str,
) -> ScriptConfig {
    ScriptConfig {
        source: ScriptSource::Package {
            from: from.to_owned(),
            pin: pin.to_owned(),
        },
        program: manifest.runtime.program().to_owned(),
        args: vec![dir.join(&manifest.entry).display().to_string()],
        dir: dir.display().to_string(),
    }
}

/// The SDKs this release ships. A package installed at `<bots>/<name>/package` imports
/// `../../sdk-js/yappers-bot.mjs` (or puts `../../sdk-py` on its path), the same layout as the
/// repository's `bots/examples/<name>`.
const SDK_JS: &str = include_str!("../../../bots/sdk-js/yappers-bot.mjs");
const SDK_JS_TYPES: &str = include_str!("../../../bots/sdk-js/yappers-bot.d.ts");
const SDK_PY: &str = include_str!("../../../bots/sdk-py/yappers_bot.py");

/// Writes the shipped SDKs to `bots/sdk-js` and `bots/sdk-py`, replacing older copies.
pub fn write_sdks(bots: &Path) -> Result<(), String> {
    for (dir, file, text) in [
        ("sdk-js", "yappers-bot.mjs", SDK_JS),
        ("sdk-js", "yappers-bot.d.ts", SDK_JS_TYPES),
        ("sdk-py", "yappers_bot.py", SDK_PY),
    ] {
        let dir = bots.join(dir);
        private_directory(&dir)?;
        private_write(&dir.join(file), text.as_bytes())?;
    }
    // Public code a script running as its own user reads.
    crate::files::traversable_directory(bots)?;
    crate::files::readable_tree(&bots.join("sdk-js"))?;
    crate::files::readable_tree(&bots.join("sdk-py"))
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
            let config = for_script_file(&path).unwrap();
            assert_eq!(config.program, program);
            assert_eq!(config.args.len(), 1);
            assert_eq!(
                PathBuf::from(&config.dir),
                root.path().canonicalize().unwrap()
            );
        }
        assert!(for_script_file(&root.path().join("missing.py")).is_err());
    }

    /// M2: only a script its runtime runs; never an executable.
    #[test]
    fn an_executable_or_extensionless_file_is_refused() {
        let root = tempfile::tempdir().unwrap();
        for name in ["bot", "bot.exe", "bot.sh", "bot.bat", "bot.py.exe"] {
            let path = root.path().join(name);
            std::fs::write(&path, "").unwrap();
            assert!(for_script_file(&path).is_err(), "{name}");
        }
    }

    #[test]
    fn the_sdks_are_written_beside_the_packages() {
        let root = tempfile::tempdir().unwrap();
        write_sdks(root.path()).unwrap();
        assert!(root.path().join("sdk-js/yappers-bot.mjs").is_file());
        assert!(root.path().join("sdk-py/yappers_bot.py").is_file());
    }
}

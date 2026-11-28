//! `--share-links`: one reusable join link per Space, appended to a JSON-lines
//! file so a person can join the run from the real app.
//!
//! Every line is `{"space": name, "link": "...", "owner": device, "atS": n}`,
//! where `atS` is seconds since the run started. The file is opened for
//! append: a run adds its Spaces to whatever an earlier run wrote.

use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::now_ms;

#[derive(Serialize)]
struct ShareLinkLine<'a> {
    space: &'a str,
    link: &'a str,
    owner: &'a str,
    #[serde(rename = "atS")]
    at_s: u64,
}

pub struct ShareLinks {
    path: PathBuf,
    started_at: u64,
}

impl ShareLinks {
    /// Opens `path` for appending, creating it (and its directory) when it is
    /// missing so a bad path fails before any bot starts.
    pub fn open(path: impl Into<PathBuf>, started_at: u64) -> Result<Self, String> {
        let path = path.into();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Self { path, started_at })
    }

    /// Appends one Space's link and answers its `atS`.
    pub fn write(&self, space: &str, link: &str, owner: &str) -> Result<u64, String> {
        let at_s = now_ms().saturating_sub(self.started_at) / 1_000;
        let mut line = serde_json::to_string(&ShareLinkLine {
            space,
            link,
            owner,
            at_s,
        })
        .map_err(|error| error.to_string())?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        file.write_all(line.as_bytes())
            .and_then(|()| file.flush())
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        Ok(at_s)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_appended_line_per_space() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("share-links.jsonl");
        std::fs::write(
            &path,
            "{\"space\":\"earlier\",\"link\":\"old\",\"owner\":\"x\",\"atS\":0}\n",
        )
        .unwrap();
        let links = ShareLinks::open(&path, now_ms().saturating_sub(2_000)).unwrap();
        let at = links
            .write("Swarm 1 blue", "yappers://join/abc", "a00-d1")
            .unwrap();
        assert!(at >= 2, "{at}");
        links
            .write("Bloat", "yappers://join/def", "a00-d2")
            .unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        let earlier: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(earlier["space"], "earlier");
        let first: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(first["space"], "Swarm 1 blue");
        assert_eq!(first["link"], "yappers://join/abc");
        assert_eq!(first["owner"], "a00-d1");
        assert!(first["atS"].as_u64().unwrap() >= 2);
        let second: serde_json::Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(second["space"], "Bloat");
        assert_eq!(second["owner"], "a00-d2");
    }

    #[test]
    fn a_missing_directory_is_created() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join("links.jsonl");
        let links = ShareLinks::open(&path, now_ms()).unwrap();
        links.write("Space", "link", "a00-d1").unwrap();
        assert!(path.is_file());
        assert_eq!(links.path(), path);
    }
}

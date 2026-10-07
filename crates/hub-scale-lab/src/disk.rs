//! Disk hygiene (an owner requirement): every lab store lives in a temp dir
//! under `target/scale-lab/tmp/` that is deleted when dropped, also on
//! panic, since a panicking test unwinds and drops it. A killed process can
//! leave one behind; deleting `target/scale-lab` removes everything the lab
//! ever wrote. Reports go to `target/scale-lab/` itself.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{LabContext, LabResult};

static PEAK_TMP_BYTES: AtomicU64 = AtomicU64::new(0);

/// The target directory: `CARGO_TARGET_DIR` when set, else the workspace's
/// own `target/`.
#[must_use]
pub fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
    }
}

/// `target/scale-lab/`: the reports.
#[must_use]
pub fn lab_dir() -> PathBuf {
    target_dir().join("scale-lab")
}

/// `target/scale-lab/tmp/`: the parent of every lab store.
#[must_use]
pub fn tmp_root() -> PathBuf {
    lab_dir().join("tmp")
}

/// A fresh temp dir for one store, deleted when dropped.
pub fn store_dir(label: &str) -> LabResult<tempfile::TempDir> {
    let root = tmp_root();
    std::fs::create_dir_all(&root).lab("create the lab temp root")?;
    tempfile::Builder::new()
        .prefix(&format!("{label}-"))
        .tempdir_in(&root)
        .lab("create a lab store dir")
}

/// Every regular file's size under `path`, recursively; a missing or
/// unreadable entry counts 0.
#[must_use]
pub fn dir_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            total += dir_bytes(&entry.path());
        } else if let Ok(metadata) = entry.metadata() {
            total += metadata.len();
        }
    }
    total
}

/// Measures every lab store of the process at once and keeps the largest
/// total seen ([`peak_bytes`]). Called after every fixture build and every
/// probe.
pub fn sample_peak() {
    PEAK_TMP_BYTES.fetch_max(dir_bytes(&tmp_root()), Ordering::Relaxed);
}

/// The most disk the lab's stores held at once in this process, as far as
/// [`sample_peak`] saw.
#[must_use]
pub fn peak_bytes() -> u64 {
    PEAK_TMP_BYTES.load(Ordering::Relaxed)
}

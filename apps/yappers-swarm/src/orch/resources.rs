//! Per-bot resource use, sampled from the OS by the orchestrator (never by
//! the bots themselves): resident and private memory and CPU time, every
//! `resources.sample_interval_s`, into `resources.csv`; and the data
//! directories' sizes at the end.

use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use serde::Serialize;

use super::procs::{Fleet, sample_process};
use crate::now_ms;

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceResources {
    pub samples: u64,
    pub peak_rss_bytes: u64,
    pub peak_private_bytes: u64,
    pub last_rss_bytes: u64,
    /// CPU time over every process the device ran.
    pub cpu_ms: u64,
    /// Wall time sampled alive.
    pub alive_ms: u64,
    pub data_dir_bytes: u64,
    #[serde(skip)]
    last_pid: u32,
    #[serde(skip)]
    last_cpu_ms: u64,
    #[serde(skip)]
    last_at: u64,
}

impl DeviceResources {
    /// Mean CPU use while alive, in percent of one core.
    #[must_use]
    pub fn cpu_percent(&self) -> f64 {
        if self.alive_ms == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let percent = self.cpu_ms as f64 * 100.0 / self.alive_ms as f64;
        percent
    }
}

pub type SharedResources = Arc<Mutex<BTreeMap<String, DeviceResources>>>;

pub fn spawn_sampler(fleet: Arc<Fleet>, interval: Duration, csv: &Path) -> SharedResources {
    let resources: SharedResources = Arc::default();
    let file = std::fs::File::create(csv).ok();
    let shared = Arc::clone(&resources);
    tokio::spawn(async move {
        let mut file = file;
        if let Some(file) = file.as_mut() {
            let _ = writeln!(file, "at_ms,device,pid,rss_bytes,private_bytes,cpu_ms");
        }
        let mut ticker = tokio::time::interval(interval);
        loop {
            ticker.tick().await;
            let at = now_ms();
            let mut lines = String::new();
            {
                let mut resources = shared.lock().unwrap_or_else(PoisonError::into_inner);
                for slot in fleet.slots() {
                    if slot.is_remote() {
                        continue;
                    }
                    let pid = slot.pid();
                    let Some(sample) = sample_process(pid) else {
                        continue;
                    };
                    let record = resources.entry(slot.id.clone()).or_default();
                    record.samples += 1;
                    record.peak_rss_bytes = record.peak_rss_bytes.max(sample.rss_bytes);
                    record.peak_private_bytes = record.peak_private_bytes.max(sample.private_bytes);
                    record.last_rss_bytes = sample.rss_bytes;
                    if record.last_pid == pid {
                        record.cpu_ms += sample.cpu_ms.saturating_sub(record.last_cpu_ms);
                        record.alive_ms += at.saturating_sub(record.last_at);
                    } else {
                        record.cpu_ms += sample.cpu_ms;
                    }
                    record.last_pid = pid;
                    record.last_cpu_ms = sample.cpu_ms;
                    record.last_at = at;
                    lines.push_str(&format!(
                        "{at},{},{pid},{},{},{}\n",
                        slot.id, sample.rss_bytes, sample.private_bytes, sample.cpu_ms
                    ));
                }
            }
            if let Some(file) = file.as_mut() {
                let _ = file.write_all(lines.as_bytes());
            }
        }
    });
    resources
}

/// The bytes under `path`.
#[must_use]
pub fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => dir_size(&entry.path()),
            Ok(_) => entry.metadata().map_or(0, |metadata| metadata.len()),
            Err(_) => 0,
        })
        .sum()
}

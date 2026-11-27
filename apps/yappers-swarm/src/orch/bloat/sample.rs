//! The bloat scenario's measurements: one device's store as `store_stats`
//! answers it, folded into the report's categories; the CSV files the
//! samples go to; and the volume's free space for the disk guard.

use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use serde::Serialize;
use serde_json::Value;

/// The report's store categories, by table name (first match wins); a
/// table no rule names is `other`, and the report lists those by name.
const CATEGORIES: [(&str, &[&str]); 5] = [
    (
        "keysGrants",
        &[
            "room_scoped_key_",
            "room_scoped_seal_recipients",
            "vault",
            "restore_rendezvous_grants",
        ],
    ),
    (
        "governance",
        &[
            "room_scoped_gov_",
            "room_scoped_checkpoint_",
            "peer_governance",
            "room_scoped_member_",
            "room_scoped_join_requests",
            "room_scoped_outgoing_joins",
            "room_scoped_pending_leaves",
            "room_scoped_room_origin",
            "room_scoped_refusals",
            "room_scoped_fallout",
            "room_scoped_held_",
            "governance",
        ],
    ),
    (
        "attachments",
        &[
            "physical_blob_",
            "content_",
            "room_scoped_attachment_refs",
            "scoped_attachment",
        ],
    ),
    (
        "messages",
        &[
            "room_scoped_op_rows",
            "room_scoped_postings",
            "room_scoped_message_",
            "room_scoped_durable_",
            "room_scoped_reaction_",
            "room_scoped_mentions",
            "room_scoped_automod_fingerprints",
            "room_scoped_read_markers",
            "room_scoped_late_unread",
            "room_scoped_decrypt_queue",
            "room_scoped_objectless",
            "room_scoped_last_seen",
            "message_archive",
            "relationship_event",
            "dm_",
            "inbox",
            "outbox",
            "pending_send",
            "local_mailbox",
            "mailbox_receipt",
        ],
    ),
    (
        "indexes",
        &[
            "room_scoped_admission_",
            "room_scoped_chain",
            "room_scoped_lane",
            "room_scoped_fingerprints",
            "room_scoped_backfill_cursors",
            "room_scoped_index_meta",
            "room_scoped_touches",
            "room_scoped_scope_revision",
            "room_scoped_delivery_watermarks",
            "room_scoped_history_window",
            "room_scoped_loss_snapshots",
            "room_scoped_key_bundles_index",
            "stream_",
            "replay_",
            "relationship_",
        ],
    ),
];

/// The tables whose growth per ban the sentinels report: the rotation's
/// keys and grants, the seals and the governance records.
pub const BAN_TABLES: [&str; 8] = [
    "room_scoped_key_grants",
    "room_scoped_key_history_grants",
    "room_scoped_key_bundles",
    "room_scoped_key_parts",
    "room_scoped_seal_recipients",
    "room_scoped_gov_records",
    "room_scoped_gov_chains",
    "room_scoped_durable_operations",
];

#[must_use]
pub fn category(table: &str) -> &'static str {
    for (name, prefixes) in CATEGORIES {
        if prefixes.iter().any(|prefix| table.starts_with(prefix)) {
            return name;
        }
    }
    "other"
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub entries: u64,
    pub stored: u64,
    pub fragmented: u64,
    pub metadata: u64,
}

/// One device's store at one time.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSample {
    pub at: u64,
    /// Seconds into the activity window.
    pub at_s: u64,
    pub device: String,
    /// `live`, `banned`, `replacement`, `sentinel` or `final`.
    pub role: String,
    /// The ban this sample comes before (sentinels).
    pub ban: Option<u32>,
    /// The data directory's bytes by part (`hubRedb`, `blobs.data`, ...).
    pub parts: BTreeMap<String, u64>,
    pub total: u64,
    pub blob_files: u64,
    /// Stored bytes and entries by category.
    pub categories: BTreeMap<String, TableRow>,
    /// The tables named in [`BAN_TABLES`] and the ones no category names.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, TableRow>,
    pub table_ms: u64,
}

impl StoreSample {
    /// Folds a `store_stats` answer.
    #[must_use]
    pub fn from_answer(
        answer: &Value,
        at: u64,
        at_s: u64,
        device: &str,
        role: &str,
        keep_all_tables: bool,
    ) -> Self {
        let mut sample = Self {
            at,
            at_s,
            device: device.to_owned(),
            role: role.to_owned(),
            total: answer["total"].as_u64().unwrap_or(0),
            blob_files: answer["blobFiles"].as_u64().unwrap_or(0),
            table_ms: answer["tableMs"].as_u64().unwrap_or(0),
            ..Self::default()
        };
        if let Some(parts) = answer["parts"].as_object() {
            for (part, bytes) in parts {
                sample
                    .parts
                    .insert(part.clone(), bytes.as_u64().unwrap_or(0));
            }
        }
        for table in answer["tables"].as_array().into_iter().flatten() {
            let name = table["name"].as_str().unwrap_or_default();
            let row = TableRow {
                entries: table["entries"].as_u64().unwrap_or(0),
                stored: table["stored"].as_u64().unwrap_or(0),
                fragmented: table["fragmented"].as_u64().unwrap_or(0),
                metadata: table["metadata"].as_u64().unwrap_or(0),
            };
            let category = category(name);
            let sum = sample.categories.entry(category.to_owned()).or_default();
            sum.entries += row.entries;
            sum.stored += row.stored;
            sum.fragmented += row.fragmented;
            sum.metadata += row.metadata;
            if keep_all_tables || category == "other" || BAN_TABLES.contains(&name) {
                sample.tables.insert(name.to_owned(), row);
            }
        }
        sample
    }

    /// Bytes of a part, 0 when absent.
    #[must_use]
    pub fn part(&self, name: &str) -> u64 {
        self.parts.get(name).copied().unwrap_or(0)
    }

    #[must_use]
    pub fn stored(&self, category: &str) -> u64 {
        self.categories
            .get(category)
            .map_or(0, |row| row.stored + row.metadata)
    }
}

/// An append-only CSV file shared by the samplers.
#[derive(Clone)]
pub struct Csv {
    file: Arc<Mutex<Option<std::fs::File>>>,
}

impl Csv {
    #[must_use]
    pub fn create(path: &Path, header: &str) -> Self {
        let file = std::fs::File::create(path).ok().map(|mut file| {
            let _ = writeln!(file, "{header}");
            file
        });
        Self {
            file: Arc::new(Mutex::new(file)),
        }
    }

    pub fn write(&self, lines: &str) {
        if lines.is_empty() {
            return;
        }
        if let Some(file) = self
            .file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            let _ = file.write_all(lines.as_bytes());
        }
    }
}

/// `tables.csv` rows of one `store_stats` answer.
#[must_use]
pub fn table_lines(answer: &Value, at_s: u64, device: &str) -> String {
    let mut lines = String::new();
    for table in answer["tables"].as_array().into_iter().flatten() {
        lines.push_str(&format!(
            "{at_s},{device},{},{},{},{},{},{}\n",
            table["name"].as_str().unwrap_or_default(),
            category(table["name"].as_str().unwrap_or_default()),
            table["entries"].as_u64().unwrap_or(0),
            table["stored"].as_u64().unwrap_or(0),
            table["metadata"].as_u64().unwrap_or(0),
            table["fragmented"].as_u64().unwrap_or(0),
        ));
    }
    lines
}

pub const TABLES_HEADER: &str = "at_s,device,table,category,entries,stored,metadata,fragmented";
pub const GROWTH_HEADER: &str = "at_s,device,role,total,hub_redb,blobs_data,blobs_other,messages,attachments,keys_grants,governance,indexes,other,blob_files";

/// `growth.csv` row of one sample.
#[must_use]
pub fn growth_line(sample: &StoreSample) -> String {
    let blobs_other = sample.part("blobs.blobsDb")
        + sample.part("blobs.outboard")
        + sample.part("blobs.temp")
        + sample.part("blobs.other");
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
        sample.at_s,
        sample.device,
        sample.role,
        sample.total,
        sample.part("hubRedb"),
        sample.part("blobs.data"),
        blobs_other,
        sample.stored("messages"),
        sample.stored("attachments"),
        sample.stored("keysGrants"),
        sample.stored("governance"),
        sample.stored("indexes"),
        sample.stored("other"),
        sample.blob_files,
    )
}

/// The free bytes on the volume holding `path`.
#[cfg(windows)]
#[must_use]
pub fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0_u64;
    let mut total = 0_u64;
    let mut free = 0_u64;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call,
    // and the three out pointers point at live u64s.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &raw mut available,
            &raw mut total,
            &raw mut free,
        )
    };
    (ok != 0).then_some(available)
}

/// The free bytes on the volume holding `path` (`df -Pk`).
#[cfg(not(windows))]
#[must_use]
pub fn free_bytes(path: &Path) -> Option<u64> {
    let output = std::process::Command::new("df")
        .arg("-Pk")
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().nth(1)?;
    let available: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(available * 1_024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_fall_into_their_categories() {
        assert_eq!(category("room_scoped_key_grants"), "keysGrants");
        assert_eq!(category("room_scoped_seal_recipients"), "keysGrants");
        assert_eq!(category("room_scoped_gov_records"), "governance");
        assert_eq!(category("room_scoped_op_rows"), "messages");
        assert_eq!(category("room_scoped_postings"), "messages");
        assert_eq!(category("room_scoped_durable_operations"), "messages");
        assert_eq!(category("physical_blob_records"), "attachments");
        assert_eq!(category("room_scoped_admission_objects"), "indexes");
        assert_eq!(category("room_scoped_chain_rows"), "indexes");
        assert_eq!(category("something_new"), "other");
    }

    #[test]
    fn a_sample_folds_its_tables() {
        let answer = serde_json::json!({
            "total": 1000, "blobFiles": 2, "tableMs": 5,
            "parts": { "hubRedb": 600, "blobs.data": 400 },
            "tables": [
                { "name": "room_scoped_op_rows", "entries": 10, "stored": 100, "metadata": 5, "fragmented": 1 },
                { "name": "room_scoped_key_grants", "entries": 3, "stored": 30, "metadata": 2, "fragmented": 0 },
                { "name": "brand_new", "entries": 1, "stored": 7, "metadata": 0, "fragmented": 0 },
            ],
        });
        let sample = StoreSample::from_answer(&answer, 1, 0, "a01-d1", "live", false);
        assert_eq!(sample.stored("messages"), 105);
        assert_eq!(sample.stored("keysGrants"), 32);
        assert!(sample.tables.contains_key("room_scoped_key_grants"));
        assert!(sample.tables.contains_key("brand_new"));
        assert!(!sample.tables.contains_key("room_scoped_op_rows"));
        assert!(growth_line(&sample).starts_with("0,a01-d1,live,1000,600,400,0,105,"));
    }
}

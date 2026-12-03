//! My Yapps on disk: one account's added Yapps in that account's own data directory.
//!
//! `my-yapps/index.json` lists the entries; each bundle is `my-yapps/<blake3>.xdc`, named by the
//! BLAKE3 of its bytes (the app identity the wire and the trust card use), so the same bundle is
//! kept once whatever its source. An unreadable index never loses the list: it is kept aside and
//! the list is rebuilt from the bundles on disk (never-brick D06), so the app always starts and
//! the next add keeps every earlier Yapp.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const DIRECTORY: &str = "my-yapps";
const INDEX: &str = "index.json";
/// Ids whose bundle could not be deleted when they were removed: a rebuilt list skips them, and
/// each later write tries the delete again (never-brick D06).
const REMOVED: &str = "removed.json";

/// Where a Yapp came from: what Update re-checks, and what the picker groups it under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum MyYappSource {
    /// The signed catalog's app `app_id`.
    Catalog {
        #[serde(rename = "appId")]
        app_id: String,
    },
    /// An add link (`yappers://yapps/add?src=`): an update document or a bundle on yappers.io.
    Link { src: String },
    /// A `.xdc` the person picked on this device.
    File,
}

/// One added Yapp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MyYapp {
    /// BLAKE3 of the bundle, lowercase hex.
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) file_name: String,
    pub(crate) size: u64,
    pub(crate) version: Option<String>,
    pub(crate) source: MyYappSource,
    pub(crate) added_at_ms: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Index {
    yapps: Vec<MyYapp>,
}

/// One account's My Yapps folder.
pub(crate) struct MyYappsStore {
    directory: PathBuf,
}

impl MyYappsStore {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self {
            directory: data_dir.join(DIRECTORY),
        }
    }

    /// The entries, newest first. A missing index is an empty list, and so is one that cannot be
    /// read right now (an I/O error: nothing is rebuilt or written while it lasts).
    pub(crate) fn list(&self) -> Vec<MyYapp> {
        let mut yapps = match self.read() {
            Ok(index) => index.yapps,
            Err(error) => {
                tracing::warn!(%error, "the My Yapps index could not be read");
                Vec::new()
            }
        };
        yapps.sort_by(|left, right| right.added_at_ms.cmp(&left.added_at_ms));
        yapps
    }

    /// Keep `bytes` as `yapp`. The same bundle again replaces its entry (a newer source or name
    /// wins); `replaces` names an entry the new one takes over (an update), whose bundle goes.
    pub(crate) fn put(
        &self,
        yapp: MyYapp,
        bytes: &[u8],
        replaces: Option<&str>,
    ) -> std::io::Result<MyYapp> {
        std::fs::create_dir_all(&self.directory)?;
        let path = self.bundle_path(&yapp.id)?;
        // A bundle a crash left torn is not this Yapp: adding it again rewrites it.
        let held = std::fs::read(&path).ok().is_some_and(|held| {
            Some(hub_core::webxdc::app_bundle_hash(&held)) == hex_hash(&yapp.id)
        });
        if !held {
            write_atomic(&path, bytes)?;
        }
        let mut index = self.read()?;
        index
            .yapps
            .retain(|held| held.id != yapp.id && Some(held.id.as_str()) != replaces);
        index.yapps.push(yapp.clone());
        self.write(&index)?;
        // Added again: no longer a removal waiting for its delete.
        self.forget_removal(&yapp.id);
        if let Some(old) = replaces.filter(|old| *old != yapp.id) {
            self.delete_bundle(old)?;
        }
        self.retry_removals();
        Ok(yapp)
    }

    /// Forget `id` and delete its bundle; answers whether it was there.
    pub(crate) fn remove(&self, id: &str) -> std::io::Result<bool> {
        let mut index = self.read()?;
        let before = index.yapps.len();
        index.yapps.retain(|held| held.id != id);
        if index.yapps.len() == before {
            return Ok(false);
        }
        self.write(&index)?;
        self.delete_bundle(id)?;
        self.retry_removals();
        Ok(true)
    }

    /// The entry `id` and its bundle bytes.
    pub(crate) fn get(&self, id: &str) -> std::io::Result<Option<(MyYapp, Vec<u8>)>> {
        let Some(yapp) = self.read()?.yapps.into_iter().find(|held| held.id == id) else {
            return Ok(None);
        };
        let bytes = std::fs::read(self.bundle_path(id)?)?;
        // A bundle changed on disk is not this entry any more.
        if hub_core::webxdc::app_bundle_hash(&bytes) != hex_hash(id).unwrap_or_default() {
            return Err(std::io::Error::other(
                "the stored Yapp does not match its hash",
            ));
        }
        Ok(Some((yapp, bytes)))
    }

    /// The index. A missing one is empty; one that cannot be read now (an I/O error) is an error,
    /// so no write replaces a good index. One that does not parse (torn by a crash, written by
    /// another build) is kept aside and the list is rebuilt from the bundles on disk, keeping
    /// what the damaged index still says about each (source, version, time added), so no
    /// later write drops the Yapps it listed.
    fn read(&self) -> std::io::Result<Index> {
        let path = self.directory.join(INDEX);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Index::default());
            }
            Err(error) => return Err(error),
        };
        match serde_json::from_slice(&bytes) {
            Ok(index) => Ok(index),
            Err(error) => {
                tracing::warn!(%error, "the My Yapps index is damaged; it is rebuilt from the bundles");
                let aside = self.directory.join(format!("{INDEX}.damaged"));
                if let Err(error) = std::fs::rename(&path, &aside) {
                    tracing::warn!(%error, "the damaged My Yapps index was not kept aside");
                }
                let index = self.rebuilt(&salvaged_entries(&bytes));
                self.write(&index)?;
                Ok(index)
            }
        }
    }

    /// One entry per bundle on disk whose bytes match its name, named from its manifest, with
    /// what `known` (the damaged index's readable entries) says about it. Removed ids stay out.
    fn rebuilt(&self, known: &[MyYapp]) -> Index {
        let removed = self.removals();
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return Index::default();
        };
        let mut yapps = Vec::new();
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(id) = file_name
                .to_str()
                .and_then(|name| name.strip_suffix(".xdc"))
            else {
                continue;
            };
            let Some(hash) = hex_hash(id) else {
                continue;
            };
            if removed.iter().any(|gone| gone == id) {
                continue;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            if hub_core::webxdc::app_bundle_hash(&bytes) != hash {
                continue;
            }
            let file = format!("{id}.xdc");
            let Ok(summary) = crate::webxdc::yapp_summary(&file, &bytes) else {
                continue;
            };
            let added_at_ms = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |at| u64::try_from(at.as_millis()).unwrap_or(u64::MAX));
            if let Some(kept) = known.iter().find(|kept| kept.id == id) {
                yapps.push(MyYapp {
                    size: bytes.len() as u64,
                    ..kept.clone()
                });
                continue;
            }
            yapps.push(MyYapp {
                id: id.to_owned(),
                name: summary.name,
                description: summary.description,
                file_name: file,
                size: bytes.len() as u64,
                version: None,
                source: MyYappSource::File,
                added_at_ms,
            });
        }
        Index { yapps }
    }

    /// The ids removed whose bundle is still to delete.
    fn removals(&self) -> Vec<String> {
        std::fs::read(self.directory.join(REMOVED))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_removals(&self, removals: &[String]) {
        let path = self.directory.join(REMOVED);
        let saved = if removals.is_empty() {
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            }
        } else {
            serde_json::to_vec(removals)
                .map_err(std::io::Error::other)
                .and_then(|bytes| write_atomic(&path, &bytes))
        };
        if let Err(error) = saved {
            tracing::warn!(%error, "the My Yapps removals were not saved");
        }
    }

    /// Deletes `id`'s bundle; one that cannot be deleted now is recorded, so it never comes
    /// back in a rebuilt list and the next write tries again.
    fn delete_bundle(&self, id: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.bundle_path(id)?) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(%error, "a removed Yapp's bundle was not deleted; retried later");
                let mut removals = self.removals();
                if !removals.iter().any(|gone| gone == id) {
                    removals.push(id.to_owned());
                    self.save_removals(&removals);
                }
            }
        }
        Ok(())
    }

    fn forget_removal(&self, id: &str) {
        let mut removals = self.removals();
        let before = removals.len();
        removals.retain(|gone| gone != id);
        if removals.len() != before {
            self.save_removals(&removals);
        }
    }

    /// Tries again the deletes recorded as waiting.
    fn retry_removals(&self) {
        let removals = self.removals();
        if removals.is_empty() {
            return;
        }
        let waiting: Vec<String> = removals
            .into_iter()
            .filter(|id| {
                self.bundle_path(id)
                    .is_ok_and(|path| match std::fs::remove_file(path) {
                        Ok(()) => false,
                        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
                    })
            })
            .collect();
        self.save_removals(&waiting);
    }

    fn write(&self, index: &Index) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(index).map_err(std::io::Error::other)?;
        write_atomic(&self.directory.join(INDEX), &bytes)
    }

    /// A bundle's file; only a 64-character lowercase hex id names one.
    fn bundle_path(&self, id: &str) -> std::io::Result<PathBuf> {
        hex_hash(id)
            .map(|_| self.directory.join(format!("{id}.xdc")))
            .ok_or_else(|| std::io::Error::other("a Yapp id is 64 lowercase hex characters"))
    }
}

/// The entries a damaged index still names, each read on its own: one that is valid JSON but
/// does not match this build (a field another build added) keeps its known fields. A torn file
/// names none.
fn salvaged_entries(bytes: &[u8]) -> Vec<MyYapp> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Vec::new();
    };
    let Some(entries) = value.get("yapps").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let mut entry = entry.as_object()?.clone();
            entry.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "id" | "name"
                        | "description"
                        | "fileName"
                        | "size"
                        | "version"
                        | "source"
                        | "addedAtMs"
                )
            });
            serde_json::from_value::<MyYapp>(serde_json::Value::Object(entry)).ok()
        })
        .collect()
}

/// The 32 bytes a lowercase hex id names, or `None`.
pub(crate) fn hex_hash(id: &str) -> Option<[u8; 32]> {
    if id.len() != 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    data_encoding::HEXLOWER
        .decode(id.as_bytes())
        .ok()?
        .try_into()
        .ok()
}

/// Writes `bytes` to a temporary beside `path`, syncs it, then renames it over `path`: a crash
/// leaves the old file or the whole new one, never a torn or empty one.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let temporary = path.with_extension("tmp");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)?;
    hub_store::sync_directory(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(bytes: &[u8], name: &str, at: u64, source: MyYappSource) -> MyYapp {
        MyYapp {
            id: data_encoding::HEXLOWER.encode(&hub_core::webxdc::app_bundle_hash(bytes)),
            name: name.to_owned(),
            description: None,
            file_name: format!("{name}.xdc"),
            size: bytes.len() as u64,
            version: None,
            source,
            added_at_ms: at,
        }
    }

    #[test]
    fn added_yapps_are_listed_newest_first_kept_once_and_removed_with_their_bundle() {
        let directory = tempfile::tempdir().unwrap();
        let store = MyYappsStore::new(directory.path());
        assert!(store.list().is_empty());
        let chess = entry(b"chess", "Chess", 1, MyYappSource::File);
        let list = entry(
            b"list",
            "List",
            2,
            MyYappSource::Catalog {
                app_id: "checklist".to_owned(),
            },
        );
        store.put(chess.clone(), b"chess", None).unwrap();
        store.put(list.clone(), b"list", None).unwrap();
        assert_eq!(store.list(), vec![list.clone(), chess.clone()]);
        // The same bundle again is one entry, with the newer source.
        let relinked = MyYapp {
            source: MyYappSource::Link {
                src: "https://yappers.io/yapps/chess.xdc".to_owned(),
            },
            added_at_ms: 3,
            ..chess.clone()
        };
        store.put(relinked.clone(), b"chess", None).unwrap();
        assert_eq!(store.list(), vec![relinked.clone(), list.clone()]);
        assert_eq!(store.get(&list.id).unwrap().unwrap().1, b"list");
        assert!(store.remove(&list.id).unwrap());
        assert!(!store.remove(&list.id).unwrap());
        assert!(
            !directory
                .path()
                .join(DIRECTORY)
                .join(format!("{}.xdc", list.id))
                .exists()
        );
        assert_eq!(store.list(), vec![relinked]);
    }

    #[test]
    fn an_update_replaces_its_entry_and_deletes_the_old_bundle() {
        let directory = tempfile::tempdir().unwrap();
        let store = MyYappsStore::new(directory.path());
        let source = MyYappSource::Link {
            src: "https://yappers.io/yapps/list.update.json".to_owned(),
        };
        let old = entry(b"v1", "List", 1, source.clone());
        store.put(old.clone(), b"v1", None).unwrap();
        let new = entry(b"v2", "List", 2, source);
        store.put(new.clone(), b"v2", Some(&old.id)).unwrap();
        assert_eq!(store.list(), vec![new]);
        assert!(
            !directory
                .path()
                .join(DIRECTORY)
                .join(format!("{}.xdc", old.id))
                .exists()
        );
    }

    fn xdc(name: &str) -> Vec<u8> {
        use std::io::Write as _;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("index.html", options).unwrap();
        writer.write_all(b"<p>hi</p>").unwrap();
        writer.start_file("manifest.toml", options).unwrap();
        writer
            .write_all(
                format!(
                    "name = \"{name}\"
"
                )
                .as_bytes(),
            )
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    /// D06 (never-brick): a torn index must not turn into an empty list that the next add then
    /// saves over every earlier Yapp, and a torn bundle is repaired by adding it again.
    #[test]
    fn a_torn_index_is_rebuilt_from_the_bundles_and_the_next_add_keeps_them() {
        let directory = tempfile::tempdir().unwrap();
        let store = MyYappsStore::new(directory.path());
        let chess_bytes = xdc("Chess");
        let list_bytes = xdc("List");
        let chess = entry(&chess_bytes, "Chess", 1, MyYappSource::File);
        let list = entry(&list_bytes, "List", 2, MyYappSource::File);
        store.put(chess.clone(), &chess_bytes, None).unwrap();
        std::fs::write(directory.path().join(DIRECTORY).join(INDEX), b"").unwrap();
        let rebuilt = store.list();
        assert_eq!(rebuilt.len(), 1, "the bundle on disk is listed again");
        assert_eq!(rebuilt[0].id, chess.id);
        assert_eq!(rebuilt[0].name, "Chess");
        store.put(list.clone(), &list_bytes, None).unwrap();
        let mut ids = store
            .list()
            .into_iter()
            .map(|yapp| yapp.id)
            .collect::<Vec<_>>();
        ids.sort();
        let mut expected = vec![chess.id.clone(), list.id.clone()];
        expected.sort();
        assert_eq!(ids, expected, "the add kept the earlier Yapp");

        // A zero-length bundle (a crash before its data reached the disk) is rewritten.
        let bundle = directory
            .path()
            .join(DIRECTORY)
            .join(format!("{}.xdc", list.id));
        std::fs::write(&bundle, b"").unwrap();
        store.put(list.clone(), &list_bytes, None).unwrap();
        assert!(store.get(&list.id).unwrap().is_some());
    }

    /// D06: an index another build wrote (a field this one does not know) is rebuilt keeping
    /// each entry's source, version and time added.
    #[test]
    fn a_rebuilt_list_keeps_what_the_damaged_index_still_says() {
        let directory = tempfile::tempdir().unwrap();
        let store = MyYappsStore::new(directory.path());
        let bytes = xdc("Chess");
        let chess = MyYapp {
            version: Some("1.2".to_owned()),
            ..entry(
                &bytes,
                "Chess",
                77,
                MyYappSource::Catalog {
                    app_id: "chess".to_owned(),
                },
            )
        };
        store.put(chess.clone(), &bytes, None).unwrap();
        let index = directory.path().join(DIRECTORY).join(INDEX);
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&index).unwrap()).unwrap();
        value["yapps"][0]["newerField"] = serde_json::json!(true);
        std::fs::write(&index, serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(store.list(), vec![chess]);
    }

    /// D06: an index that cannot be read now (an I/O error) refuses the write instead of
    /// replacing it with a rebuilt or empty one.
    #[test]
    fn an_unreadable_index_refuses_the_write() {
        let directory = tempfile::tempdir().unwrap();
        let store = MyYappsStore::new(directory.path());
        std::fs::create_dir_all(directory.path().join(DIRECTORY).join(INDEX)).unwrap();
        let bytes = xdc("Chess");
        let chess = entry(&bytes, "Chess", 1, MyYappSource::File);
        assert!(store.put(chess, &bytes, None).is_err());
        assert!(store.list().is_empty());
        assert!(directory.path().join(DIRECTORY).join(INDEX).is_dir());
    }

    /// D06: a removed Yapp whose bundle could not be deleted never comes back in a rebuilt list.
    #[test]
    fn a_removed_yapp_whose_delete_failed_stays_removed() {
        let directory = tempfile::tempdir().unwrap();
        let store = MyYappsStore::new(directory.path());
        let bytes = xdc("Chess");
        let chess = entry(&bytes, "Chess", 1, MyYappSource::File);
        store.put(chess.clone(), &bytes, None).unwrap();
        let bundle = directory
            .path()
            .join(DIRECTORY)
            .join(format!("{}.xdc", chess.id));
        // A folder in its place makes the delete fail.
        std::fs::remove_file(&bundle).unwrap();
        std::fs::create_dir(&bundle).unwrap();
        assert!(store.remove(&chess.id).unwrap());
        std::fs::remove_dir(&bundle).unwrap();
        std::fs::write(&bundle, &bytes).unwrap();
        std::fs::write(directory.path().join(DIRECTORY).join(INDEX), b"{ torn").unwrap();
        assert!(store.list().is_empty(), "the removal holds");
        // Adding it again brings it back and ends the removal.
        store.put(chess.clone(), &bytes, None).unwrap();
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn a_changed_bundle_is_refused_and_left_out_of_a_rebuilt_list() {
        let directory = tempfile::tempdir().unwrap();
        let store = MyYappsStore::new(directory.path());
        let chess = entry(b"chess", "Chess", 1, MyYappSource::File);
        store.put(chess.clone(), b"chess", None).unwrap();
        std::fs::write(
            directory
                .path()
                .join(DIRECTORY)
                .join(format!("{}.xdc", chess.id)),
            b"other",
        )
        .unwrap();
        assert!(store.get(&chess.id).is_err());
        std::fs::write(directory.path().join(DIRECTORY).join(INDEX), b"{not json").unwrap();
        // The changed bundle no longer matches its name, so the rebuilt list skips it.
        assert!(store.list().is_empty());
        // A path-like id never names a file.
        assert!(store.get("../index").is_err() || store.get("../index").unwrap().is_none());
        assert!(hex_hash("../../secret").is_none());
    }
}

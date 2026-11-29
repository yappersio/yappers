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

    /// The entries, newest first. A missing or unreadable index is an empty list.
    pub(crate) fn list(&self) -> Vec<MyYapp> {
        let mut yapps = self.read().yapps;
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
        let mut index = self.read();
        index
            .yapps
            .retain(|held| held.id != yapp.id && Some(held.id.as_str()) != replaces);
        index.yapps.push(yapp.clone());
        self.write(&index)?;
        if let Some(old) = replaces.filter(|old| *old != yapp.id) {
            let _ = std::fs::remove_file(self.bundle_path(old)?);
        }
        Ok(yapp)
    }

    /// Forget `id` and delete its bundle; answers whether it was there.
    pub(crate) fn remove(&self, id: &str) -> std::io::Result<bool> {
        let mut index = self.read();
        let before = index.yapps.len();
        index.yapps.retain(|held| held.id != id);
        if index.yapps.len() == before {
            return Ok(false);
        }
        self.write(&index)?;
        let _ = std::fs::remove_file(self.bundle_path(id)?);
        Ok(true)
    }

    /// The entry `id` and its bundle bytes.
    pub(crate) fn get(&self, id: &str) -> std::io::Result<Option<(MyYapp, Vec<u8>)>> {
        let Some(yapp) = self.read().yapps.into_iter().find(|held| held.id == id) else {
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

    /// The index. A missing one is empty. One that cannot be read (torn by a crash, written by
    /// another build) is moved aside and the list is rebuilt from the bundles on disk, so no
    /// later write drops the Yapps it listed.
    fn read(&self) -> Index {
        let path = self.directory.join(INDEX);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Index::default(),
            Err(error) => {
                tracing::warn!(%error, "the My Yapps index could not be read");
                return self.rebuilt();
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(index) => index,
            Err(error) => {
                tracing::warn!(%error, "the My Yapps index is damaged; it is rebuilt from the bundles");
                let aside = self.directory.join(format!("{INDEX}.damaged"));
                if let Err(error) = std::fs::rename(&path, &aside) {
                    tracing::warn!(%error, "the damaged My Yapps index was not kept aside");
                }
                let index = self.rebuilt();
                if let Err(error) = self.write(&index) {
                    tracing::warn!(%error, "the rebuilt My Yapps index was not saved");
                }
                index
            }
        }
    }

    /// One entry per bundle on disk whose bytes match its name, named from its manifest.
    fn rebuilt(&self) -> Index {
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

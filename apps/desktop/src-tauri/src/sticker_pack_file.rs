//! Importing a sticker pack from a zip file: the zip the website's sticker pack maker (and the
//! app's own Export file) writes, one folder with `pack.json` and its images, or `pack.json` at
//! the zip's root.
//!
//! The zip is a [`PackSource`]: the pack is read through exactly the link import's
//! [`fetch_manifest`] and [`fetch_sticker`], so the same `parse_manifest`, the same path rule
//! (`resolve_file_url`: no `..`, no absolute paths, nothing outside the manifest's folder) and the
//! same `import_sticker` conversion apply. The archive is checked before anything is inflated:
//! - the zip itself is at most [`PACK_ARCHIVE_MAX_BYTES`];
//! - no entry is encrypted and no two entries share a name;
//! - the declared sizes of all entries add up to at most [`PACK_CONTENT_MAX_BYTES`];
//! - exactly one `pack.json`, at the root or inside one top folder.
//!
//! Each read is then held to its limit twice: the entry's declared size, and the bytes actually
//! inflated (a lying header stops at the limit), so a zip bomb never grows past what one image
//! may be.
//!
//! One file is open at a time: opening another closes the first.

use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex};

use hub_crypto::{EntropySource, OsEntropy};
use reqwest::Url;
use zip::ZipArchive;

use crate::sticker_pack_link::{
    PACK_MANIFEST_MAX_BYTES, PackLinkError, PackLinkManifest, PackSource, fetch_manifest,
    fetch_sticker, safe_segment,
};

/// The largest zip read.
pub(crate) const PACK_ARCHIVE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// The most bytes all entries may declare, inflated: a full pack of images plus its manifest.
pub(crate) const PACK_CONTENT_MAX_BYTES: u64 = 30 * 1024 * 1024 + PACK_MANIFEST_MAX_BYTES as u64;
/// The origin a zip's entries are named under, so the link import's URL rules apply unchanged.
/// `.invalid` can never resolve to a real host.
const FILE_HOST: &str = "pack-file.invalid";

/// A zip held in memory, read entry by entry.
pub(crate) struct ZipPackSource {
    archive: Arc<Vec<u8>>,
    names: HashSet<String>,
}

impl ZipPackSource {
    /// Checks the archive and finds its `pack.json`; answers the source and the link the pack is
    /// read under.
    pub(crate) fn open(bytes: Vec<u8>) -> Result<(Self, String), PackLinkError> {
        if bytes.is_empty() {
            return Err(PackLinkError::NotAPack);
        }
        if bytes.len() > PACK_ARCHIVE_MAX_BYTES {
            return Err(PackLinkError::TooLarge);
        }
        let mut archive =
            ZipArchive::new(Cursor::new(&bytes[..])).map_err(|_| PackLinkError::NotAPack)?;
        // The zip crate indexes entries by name, so a repeated name hides one copy: the central
        // directory must list exactly the entries the archive exposes.
        if central_directory_entries(&bytes) != Some(archive.len()) {
            return Err(PackLinkError::Unsafe);
        }
        let mut names = HashSet::new();
        let mut declared: u64 = 0;
        let mut manifests = Vec::new();
        for index in 0..archive.len() {
            let entry = archive
                .by_index_raw(index)
                .map_err(|_| PackLinkError::NotAPack)?;
            if entry.encrypted() {
                return Err(PackLinkError::Unsafe);
            }
            let name = entry
                .name()
                .map_err(|_| PackLinkError::NotAPack)?
                .into_owned();
            declared = declared.saturating_add(entry.size());
            if declared > PACK_CONTENT_MAX_BYTES {
                return Err(PackLinkError::TooLarge);
            }
            if entry.is_dir() {
                continue;
            }
            if !names.insert(name.clone()) {
                return Err(PackLinkError::Unsafe);
            }
            if name == "pack.json" || name.strip_suffix("/pack.json").is_some_and(safe_segment) {
                manifests.push(name);
            }
        }
        let [manifest] = manifests.as_slice() else {
            return Err(PackLinkError::NotAPack);
        };
        let link = format!("https://{FILE_HOST}/{manifest}");
        Ok((
            Self {
                archive: Arc::new(bytes),
                names,
            },
            link,
        ))
    }
}

/// The entry count the end-of-central-directory record states (the last one in the zip), or `None`
/// when there is no such record. A pack never needs Zip64 (65,535 entries or more).
fn central_directory_entries(bytes: &[u8]) -> Option<usize> {
    const RECORD: usize = 22;
    let start = bytes.len().checked_sub(RECORD)?;
    let floor = start.saturating_sub(usize::from(u16::MAX));
    (floor..=start).rev().find_map(|at| {
        let record = &bytes[at..at + RECORD];
        (record[..4] == [0x50, 0x4b, 0x05, 0x06])
            .then(|| usize::from(u16::from_le_bytes([record[10], record[11]])))
    })
}

impl PackSource for ZipPackSource {
    async fn get(&self, url: &Url, limit: usize) -> Result<Vec<u8>, PackLinkError> {
        if url.host_str() != Some(FILE_HOST) {
            return Err(PackLinkError::Unsafe);
        }
        let name = url.path().trim_start_matches('/');
        if !self.names.contains(name) {
            return Err(PackLinkError::NotFound);
        }
        let mut archive =
            ZipArchive::new(Cursor::new(&self.archive[..])).map_err(|_| PackLinkError::NotAPack)?;
        let entry = archive.by_name(name).map_err(|_| PackLinkError::NotFound)?;
        if entry.size() > limit as u64 {
            return Err(PackLinkError::TooLarge);
        }
        let mut bytes = Vec::new();
        entry
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| PackLinkError::NotAPack)?;
        if bytes.len() > limit {
            return Err(PackLinkError::TooLarge);
        }
        Ok(bytes)
    }
}

/// The open file: its token, source and link.
struct OpenPack {
    token: String,
    source: Arc<ZipPackSource>,
    link: String,
}

static OPEN: Mutex<Option<OpenPack>> = Mutex::new(None);

/// Opens a zip as the pack being imported (closing any other) and reads its manifest.
pub(crate) async fn open_pack(bytes: Vec<u8>) -> Result<(String, PackLinkManifest), PackLinkError> {
    let (source, link) = ZipPackSource::open(bytes)?;
    let (_, manifest) = fetch_manifest(&source, &link).await?;
    let mut token = [0u8; 16];
    OsEntropy
        .fill(&mut token)
        .map_err(|_| PackLinkError::Unavailable)?;
    let token = data_encoding::HEXLOWER.encode(&token);
    *OPEN.lock().map_err(|_| PackLinkError::Unavailable)? = Some(OpenPack {
        token: token.clone(),
        source: Arc::new(source),
        link,
    });
    Ok((token, manifest))
}

/// Image `file` of the open pack `token` names, converted into a canonical sticker.
pub(crate) async fn pack_sticker(
    token: &str,
    file: &str,
) -> Result<hub_app::ImportedSticker, PackLinkError> {
    let (source, link) = {
        let open = OPEN.lock().map_err(|_| PackLinkError::Unavailable)?;
        let open = open
            .as_ref()
            .filter(|open| open.token == token)
            .ok_or(PackLinkError::NotFound)?;
        (Arc::clone(&open.source), open.link.clone())
    };
    fetch_sticker(source.as_ref(), &link, file).await
}

/// Forgets the open pack `token` names (after Add, Cancel or closing the dialog).
pub(crate) fn close_pack(token: &str) {
    if let Ok(mut open) = OPEN.lock()
        && open.as_ref().is_some_and(|open| open.token == token)
    {
        *open = None;
    }
}

#[cfg(test)]
#[path = "sticker_pack_file_tests.rs"]
mod tests;

//! Public sticker packs over the network: what this device serves, the
//! protocol that serves it, and the client that copies a pack from the peers
//! that hold it.
//!
//! **What is served.** Only items of public packs this device holds:
//! - a signed manifest of one of this account's published packs
//!   (`expressions/packs/<pack id>.manifest`), or of a public pack it copied
//!   (`expressions/packs/copied/<manifest hash>.manifest`);
//! - a sticker one of those manifests lists, read from this account's
//!   sticker folder and re-hashed before it is sent.
//!
//! Nothing else is reachable: the index is built from those manifests alone,
//! so a private pack (which has no manifest), a DM or Space attachment (which
//! lives in the encrypted content store, a different place entirely) or any
//! other file is answered "none". Unpublishing deletes the manifest and
//! deleting a copied pack deletes its copy, which is the unpin: the next
//! request finds nothing.
//!
//! **Protocol.** `/hub/sticker-pack/1`: one request per stream naming an
//! item by kind and BLAKE3 hash alone -- never a conversation, a Space or a
//! sender -- and one response with the item or none. Bounded by the router's
//! per-protocol connection and stream limits, the responder work permits
//! (global concurrency), and a per-peer and a global budget of requests and
//! bytes a minute.
//!
//! **Client.** [`NetworkStickerPackPeers`] asks known peers only, in order:
//! the pack author's devices, then the sender's, then members of the Space
//! the sticker was seen in that this device is connected to. Each attempt
//! has a timeout and the number of peers asked is bounded. What comes back
//! is verified by [`crate::copy_sticker_pack`].

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hub_core::{
    bounded::BoundedBytes,
    codec::decode_canonical_body,
    ids::{AccountId, IrohEndpointId, RoomId},
    sticker::STICKER_MAX_BYTES,
    sticker_pack::{
        STICKER_PACK_ITEM_MAX_BYTES, STICKER_PACK_MANIFEST_BYTES, StickerPackItemKind,
        StickerPackManifest, StickerPackRequest, StickerPackResponse,
    },
    wire::WireVersion,
};
use hub_net::{
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint, IrohEndpointAddr,
    ProtocolAcceptError, endpoint_addr_from_id, read_wire_body, write_wire_body,
};

use hub_crypto::{DataAtRestKey, DataPurpose, data_at_rest::SealedFiles};

use crate::{HubApp, StickerPackError, StickerPackPeers};

/// The account-local folder of canonical sticker WebP files.
pub const STICKER_DIRECTORY: &str = "expressions/stickers";
/// The account-local folder of this account's published pack manifests.
pub const PACK_MANIFEST_DIRECTORY: &str = "expressions/packs";
/// Inside [`PACK_MANIFEST_DIRECTORY`]: manifests of public packs copied here.
pub const COPIED_PACK_DIRECTORY: &str = "copied";

/// The most manifests the index reads: published and copied together.
const MAX_INDEXED_MANIFESTS: usize = 512;
/// One request's time bound on either side.
const ITEM_TIMEOUT: Duration = Duration::from_secs(10);
/// The most peers one item is asked from.
const MAX_PEERS_ASKED: usize = 8;
/// The most connected Space members asked besides the author and sender.
const CONNECTED_MEMBERS_ASKED: usize = 4;
/// What one peer may ask in a minute.
const PEER_REQUESTS_PER_MINUTE: u32 = 240;
const PEER_BYTES_PER_MINUTE: u64 = 32 * 1024 * 1024;
/// What every peer together may ask in a minute.
const GLOBAL_BYTES_PER_MINUTE: u64 = 128 * 1024 * 1024;
/// The most peers the budget remembers at once.
const MAX_BUDGET_PEERS: usize = 1024;
const BUDGET_WINDOW: Duration = Duration::from_secs(60);

#[cfg(test)]
thread_local! {
    /// How many sealed manifests this thread opened to answer requests.
    pub(crate) static MANIFEST_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The sealed-file purpose of a personal sticker's canonical WebP.
pub const STICKER_FILE_PURPOSE: &str = "personal-sticker";
/// The sealed-file purpose of a public pack's signed manifest.
pub const PACK_MANIFEST_FILE_PURPOSE: &str = "sticker-pack-manifest";

/// Where this account keeps public pack data -- its sticker folder and its
/// manifests folder -- and the data folder's sealer of personal files: every
/// sticker and manifest is sealed at rest (ADR 0067) and opened in memory.
pub struct StickerPackFolders {
    pub stickers: PathBuf,
    pub manifests: PathBuf,
    files: SealedFiles,
    index: Arc<StickerPackIndex>,
}

/// What the manifests one account serves name (M20): each manifest's BLAKE3 hash and the file
/// that holds it, and every sticker they list. Read from the sealed manifests once, then kept
/// until one of [`StickerPackFolders`]' manifest writers changes them, so a request opens no
/// manifest it does not answer with. Memory only, one per [`HubApp`].
#[derive(Default)]
pub(crate) struct StickerPackIndex {
    state: Mutex<IndexState>,
}

#[derive(Default)]
struct IndexState {
    /// Bumped by every manifest change, so an index read across one is not kept.
    generation: u64,
    index: Option<Arc<ManifestIndex>>,
}

#[derive(Default)]
struct ManifestIndex {
    manifests: HashMap<[u8; 32], PathBuf>,
    stickers: HashSet<[u8; 32]>,
}

impl StickerPackIndex {
    fn changed(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.generation = state.generation.wrapping_add(1);
        state.index = None;
    }
}

impl std::fmt::Debug for StickerPackFolders {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StickerPackFolders")
            .field("stickers", &self.stickers)
            .field("manifests", &self.manifests)
            .finish_non_exhaustive()
    }
}

impl StickerPackFolders {
    /// The folders of the account `app` opens, under its data folder key, sharing `app`'s
    /// served-manifest index.
    #[must_use]
    pub fn of(app: &HubApp) -> Self {
        let store = app.store();
        Self {
            index: Arc::clone(&app.sticker_pack_index),
            ..Self::with_key(store.data_dir(), store.data_key())
        }
    }

    /// The folders under `data_dir`, sealed with `key`'s personal-file subkey, with an index of
    /// their own.
    #[must_use]
    pub fn with_key(data_dir: &Path, key: &DataAtRestKey) -> Self {
        Self {
            stickers: data_dir.join(STICKER_DIRECTORY),
            manifests: data_dir.join(PACK_MANIFEST_DIRECTORY),
            files: key.sealed_files(DataPurpose::Avatars),
            index: Arc::default(),
        }
    }

    /// The opened sticker `id`, re-hashed against it; `None` when absent,
    /// unreadable or not those bytes.
    #[must_use]
    pub fn sticker(&self, id: &[u8; 32], max_bytes: usize) -> Option<Vec<u8>> {
        let path = self.stickers.join(format!("{}.webp", hex(id)));
        let bytes = self.files.read(&path, STICKER_FILE_PURPOSE).ok()??.to_vec();
        (bytes.len() <= max_bytes && blake3::hash(&bytes).as_bytes() == id).then_some(bytes)
    }

    /// Stores canonical sticker `bytes`, sealed, once per identity, for a holder other than a
    /// received message (a pack, a Space, a sent DM, a forward); answers the sticker id. An
    /// existing file at the identity's path that does not open and re-hash to it is replaced,
    /// so a bad copy never hides the checked one.
    pub fn write_sticker(&self, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
        self.write_sticker_reporting(bytes).map(|(id, _)| id)
    }

    /// [`Self::write_sticker`], also answering whether this call wrote the file (`false` when
    /// a checked copy was already there). The sticker folder is shared by personal, received,
    /// pack and Space stickers, so a caller that stores a sticker only for a moment removes it
    /// again only when it was the one that wrote it. Under the sticker lock, in the same step
    /// as the write, the file stops being the received messages' alone: their last mark going
    /// no longer takes it.
    pub fn write_sticker_reporting(&self, bytes: &[u8]) -> std::io::Result<([u8; 32], bool)> {
        let _guard = received_lock();
        let written = self.write_sticker_file(bytes)?;
        self.release_from_received(&written.0)?;
        Ok(written)
    }

    /// Stores canonical sticker `bytes` as the person's own sticker, answering the id and
    /// whether this call wrote the file. A file that was the received messages' alone becomes
    /// the person's, under the sticker lock in the same step as the write, and remembers that
    /// (`adopted`): a personal delete while a received message still needs it hands it back to
    /// those messages ([`Self::remove_sticker`]).
    pub fn store_personal_sticker(&self, bytes: &[u8]) -> std::io::Result<([u8; 32], bool)> {
        let _guard = received_lock();
        let (id, created) = self.write_sticker_file(bytes)?;
        let marks = self.received_marks().join(hex(&id));
        if marks.join(RECEIVED_ORIGIN).exists() || marks.join(RECEIVED_PENDING).exists() {
            touch(&marks.join(RECEIVED_ADOPTED))?;
            remove_if_present(&marks.join(RECEIVED_ORIGIN))?;
            remove_if_present(&marks.join(RECEIVED_PENDING))?;
        }
        Ok((id, created))
    }

    /// Stores canonical sticker `bytes` while the person previews it as their own (the add
    /// sticker dialog), answering the id, whether this call wrote the file, and whether the
    /// file was the received messages' alone until now (`pending`).
    ///
    /// The preview does not make the file the person's: it stays the messages' while they need
    /// it, held from the sweep meanwhile. A confirmed save stores it again
    /// ([`Self::store_personal_sticker`]); a cancel deletes it when the preview wrote it or it
    /// was pending ([`Self::remove_sticker`], which hands a pending file back to its messages).
    pub fn preview_personal_sticker(
        &self,
        bytes: &[u8],
    ) -> std::io::Result<([u8; 32], bool, bool)> {
        let _guard = received_lock();
        let (id, created) = self.write_sticker_file(bytes)?;
        let marks = self.received_marks().join(hex(&id));
        let pending = marks.join(RECEIVED_ORIGIN).exists();
        if pending {
            touch(&marks.join(RECEIVED_PENDING))?;
            remove_if_present(&marks.join(RECEIVED_ORIGIN))?;
        }
        Ok((
            id,
            created,
            pending || marks.join(RECEIVED_PENDING).exists(),
        ))
    }

    /// Stores canonical sticker `bytes` a Space's sticker message shows. The Space holds the
    /// file from then on: no personal delete removes it ([`Self::remove_sticker`]).
    pub fn write_space_sticker(&self, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
        let _guard = received_lock();
        let (id, _) = self.write_sticker_file(bytes)?;
        self.release_from_received(&id)?;
        let held = self.space_marks();
        std::fs::create_dir_all(&held)?;
        touch(&held.join(hex(&id)))?;
        Ok(id)
    }

    /// Where the marks of stickers a Space sticker message shows live, one empty file per id.
    fn space_marks(&self) -> PathBuf {
        self.stickers.with_file_name("stickers-space")
    }

    /// Runs `write`, which puts stickers `ids` into this folder (a catalog pack moved in from
    /// staging), under the sticker lock, and once it succeeds none of those files is the
    /// received messages' alone any more. A failed `write` changes no mark.
    pub fn hold_stickers<R>(
        &self,
        ids: &[[u8; 32]],
        write: impl FnOnce() -> std::io::Result<R>,
    ) -> std::io::Result<R> {
        let _guard = received_lock();
        let result = write()?;
        for id in ids {
            self.release_from_received(id)?;
        }
        Ok(result)
    }

    /// Writes canonical sticker `bytes` into a staging folder that no mark ever names, whose
    /// files a caller moves in under [`Self::hold_stickers`]. Takes no lock.
    pub fn write_staged_sticker(&self, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
        self.write_sticker_file(bytes).map(|(id, _)| id)
    }

    /// The file write every store shares; the caller holds the sticker lock where marks apply.
    fn write_sticker_file(&self, bytes: &[u8]) -> std::io::Result<([u8; 32], bool)> {
        let id = *blake3::hash(bytes).as_bytes();
        std::fs::create_dir_all(&self.stickers)?;
        let path = self.sticker_path(&id);
        let created = !path.exists() || self.sticker(&id, STICKER_MAX_BYTES as usize).is_none();
        if created {
            // Sealed and replaced atomically: a reader never sees half a
            // sticker, and one identity is one file.
            self.files.write(&path, STICKER_FILE_PURPOSE, bytes)?;
        }
        Ok((id, created))
    }

    /// Sticker `id` has a holder besides received messages: neither `origin` nor `adopted`
    /// stays. The caller holds the sticker lock.
    fn release_from_received(&self, id: &[u8; 32]) -> std::io::Result<()> {
        let marks = self.received_marks().join(hex(id));
        remove_if_present(&marks.join(RECEIVED_ORIGIN))?;
        remove_if_present(&marks.join(RECEIVED_ADOPTED))?;
        remove_if_present(&marks.join(RECEIVED_PENDING))
    }

    /// Where the marks of stickers received messages need live, beside the sticker folder
    /// (never in it, so the folder holds only stickers): one folder per sticker id, holding one
    /// empty file per message delivery that needs it, `origin` while the file is the received
    /// messages' alone, and `adopted` while it is the person's own sticker but was theirs alone
    /// before.
    fn received_marks(&self) -> PathBuf {
        self.stickers.with_file_name("stickers-received")
    }

    /// The marks indexed by delivery: one file per delivery, holding its sticker id in hex, so
    /// the messages that went are swept by id ([`Self::sweep_received_deliveries`]).
    fn received_deliveries(&self) -> PathBuf {
        self.stickers.with_file_name("stickers-received-deliveries")
    }

    fn sticker_path(&self, id: &[u8; 32]) -> PathBuf {
        self.stickers.join(format!("{}.webp", hex(id)))
    }

    /// Notes, under the sticker lock, that the received message delivered as `delivery` needs
    /// sticker `id`: its mark and its delivery index entry. The caller holds the lock.
    fn mark_received(&self, id: &[u8; 32], delivery: &[u8]) -> std::io::Result<()> {
        let delivery = data_encoding::HEXLOWER.encode(delivery);
        let marks = self.received_marks().join(hex(id));
        let mark = marks.join(&delivery);
        if mark.exists() {
            return Ok(());
        }
        let index = self.received_deliveries();
        std::fs::create_dir_all(&index)?;
        std::fs::write(index.join(&delivery), hex(id))?;
        std::fs::create_dir_all(&marks)?;
        touch(&mark)
    }

    /// Keeps canonical sticker `bytes` for the received message delivered as `delivery`, whose
    /// own ciphertext is let go once the plaintext is here: the mark goes in first, under the
    /// process-wide sticker lock, so no delete or sweep removes the file in between. A file
    /// this call wrote is the received messages' own (`origin`) and goes with their last mark.
    pub fn write_received_sticker(
        &self,
        bytes: &[u8],
        delivery: &[u8],
    ) -> std::io::Result<[u8; 32]> {
        let _guard = received_lock();
        let id = *blake3::hash(bytes).as_bytes();
        self.mark_received(&id, delivery)?;
        let (_, created) = self.write_sticker_file(bytes)?;
        if created {
            touch(&self.received_marks().join(hex(&id)).join(RECEIVED_ORIGIN))?;
        }
        Ok(id)
    }

    /// Notes that the received message delivered as `delivery` shows sticker `id`, already in
    /// this folder (a pack's, a personal sticker or an earlier message's): its mark, so the
    /// message keeps the file while it needs it, without making the file the messages' own.
    pub fn note_received_sticker(&self, id: &[u8; 32], delivery: &[u8]) -> std::io::Result<()> {
        let _guard = received_lock();
        self.mark_received(id, delivery)
    }

    /// Whether a received message still needs sticker `id`.
    #[must_use]
    pub fn kept_for_received(&self, id: &[u8; 32]) -> bool {
        has_delivery_marks(&self.received_marks().join(hex(id)))
    }

    /// Removes sticker `id`'s file, a personal delete or a forward's cleanup, checked under the
    /// sticker lock at the moment of removal. While a received message still needs the file it
    /// stays; when it was those messages' alone before the person stored it (`adopted`) it is
    /// handed back to them, so it goes with the last of them. Answers whether the file went
    /// (or was already gone).
    pub fn remove_sticker(&self, id: &[u8; 32]) -> std::io::Result<bool> {
        let _guard = received_lock();
        let marks = self.received_marks().join(hex(id));
        if has_delivery_marks(&marks) {
            if marks.join(RECEIVED_ADOPTED).exists() || marks.join(RECEIVED_PENDING).exists() {
                touch(&marks.join(RECEIVED_ORIGIN))?;
                remove_if_present(&marks.join(RECEIVED_ADOPTED))?;
                remove_if_present(&marks.join(RECEIVED_PENDING))?;
            }
            return Ok(false);
        }
        // A Space sticker message still shows it: only the personal entry goes.
        if self.space_marks().join(hex(id)).exists() {
            if marks.exists() {
                std::fs::remove_dir_all(&marks)?;
            }
            return Ok(false);
        }
        remove_if_present(&self.sticker_path(id))?;
        if marks.exists() {
            std::fs::remove_dir_all(&marks)?;
        }
        Ok(true)
    }

    /// Drops every received-sticker mark whose delivery `still_needed` no longer names (the
    /// message expired, was deleted, its conversation cleared or its friend removed), reading
    /// every mark: the start-time pass. Later passes sweep only the deliveries that went
    /// ([`Self::sweep_received_deliveries`]). A sticker no mark is left for goes too when it was
    /// the received messages' own. An entry that cannot be read is logged and passed over (a
    /// stray file is removed). Answers how many sticker files went.
    pub fn sweep_received(&self, still_needed: impl Fn(&[u8]) -> bool) -> std::io::Result<usize> {
        let _guard = received_lock();
        let mut removed = 0;
        for entry in read_dir_or_empty(&self.received_marks())? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(?error, "a received sticker mark folder could not be read");
                    continue;
                }
            };
            match self.sweep_marks_folder(&entry, &still_needed) {
                Ok(true) => removed += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(?error, "a received sticker mark folder was not swept");
                }
            }
        }
        // Index entries whose mark is gone (a crash between the two) go too.
        for entry in read_dir_or_empty(&self.received_deliveries())? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let marked = std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|id| decode_hex32(id.trim()))
                .is_some_and(|id| self.received_marks().join(hex(&id)).join(&name).exists());
            if !marked && let Err(error) = remove_path(&entry.path()) {
                tracing::warn!(?error, "a received sticker delivery entry was not removed");
            }
        }
        Ok(removed)
    }

    /// One sticker's mark folder in [`Self::sweep_received`]: answers whether its file went.
    fn sweep_marks_folder(
        &self,
        entry: &std::fs::DirEntry,
        still_needed: &impl Fn(&[u8]) -> bool,
    ) -> std::io::Result<bool> {
        let marks = entry.path();
        let id = decode_hex32(&entry.file_name().to_string_lossy());
        let (Some(id), true) = (id, entry.file_type()?.is_dir()) else {
            tracing::warn!(path = ?marks, "a stray entry among the received sticker marks goes");
            remove_path(&marks)?;
            return Ok(false);
        };
        for mark in std::fs::read_dir(&marks)? {
            let mark = match mark {
                Ok(mark) => mark,
                Err(error) => {
                    tracing::warn!(?error, "a received sticker mark could not be read");
                    continue;
                }
            };
            let name = mark.file_name().to_string_lossy().into_owned();
            if let Some(delivery) = decode_delivery(&name)
                && !still_needed(&delivery)
            {
                remove_if_present(&mark.path())?;
                remove_if_present(&self.received_deliveries().join(&name))?;
            }
        }
        self.settle_marks(&id)
    }

    /// Sweeps the marks of `deliveries` alone (incoming messages whose archived files went),
    /// each found by its delivery index entry: no other mark is read. A delivery
    /// `still_needed` still names keeps its mark. Answers how many sticker files went.
    pub fn sweep_received_deliveries(
        &self,
        deliveries: &[&[u8]],
        still_needed: impl Fn(&[u8]) -> bool,
    ) -> std::io::Result<usize> {
        let _guard = received_lock();
        let mut removed = 0;
        for &delivery in deliveries {
            let name = data_encoding::HEXLOWER.encode(delivery);
            let index = self.received_deliveries().join(&name);
            let id = match std::fs::read_to_string(&index) {
                Ok(id) => decode_hex32(id.trim()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "a received sticker delivery entry could not be read"
                    );
                    continue;
                }
            };
            let Some(id) = id else {
                remove_if_present(&index)?;
                continue;
            };
            if still_needed(delivery) {
                continue;
            }
            remove_if_present(&self.received_marks().join(hex(&id)).join(&name))?;
            remove_if_present(&index)?;
            if self.settle_marks(&id)? {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Once no delivery mark of sticker `id` is left, its mark folder goes, and its file with it
    /// when the file was the received messages' alone. Answers whether the file went. The
    /// caller holds the sticker lock.
    fn settle_marks(&self, id: &[u8; 32]) -> std::io::Result<bool> {
        let marks = self.received_marks().join(hex(id));
        // A file the person is previewing waits for the save or the cancel.
        if !marks.exists() || has_delivery_marks(&marks) || marks.join(RECEIVED_PENDING).exists() {
            return Ok(false);
        }
        let owned = marks.join(RECEIVED_ORIGIN).exists();
        if owned {
            remove_if_present(&self.sticker_path(id))?;
        }
        std::fs::remove_dir_all(&marks)?;
        Ok(owned)
    }

    fn published_path(&self, pack_id: &[u8; 16]) -> PathBuf {
        self.manifests.join(format!(
            "{}.manifest",
            data_encoding::HEXLOWER.encode(pack_id)
        ))
    }

    /// The opened manifest of this account's published pack `pack_id`.
    #[must_use]
    pub fn published_manifest(&self, pack_id: &[u8; 16]) -> Option<Vec<u8>> {
        let bytes = self
            .files
            .read(&self.published_path(pack_id), PACK_MANIFEST_FILE_PURPOSE)
            .ok()??;
        (!bytes.is_empty() && bytes.len() <= STICKER_PACK_MANIFEST_BYTES).then(|| bytes.to_vec())
    }

    /// Publishes (or republishes) pack `pack_id` with manifest `bytes`, sealed.
    pub fn write_published_manifest(
        &self,
        pack_id: &[u8; 16],
        bytes: &[u8],
    ) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.manifests)?;
        let written = self.files.write(
            &self.published_path(pack_id),
            PACK_MANIFEST_FILE_PURPOSE,
            bytes,
        );
        self.index.changed();
        written
    }

    /// Unpublishes pack `pack_id`: this device no longer serves it.
    pub fn remove_published_manifest(&self, pack_id: &[u8; 16]) -> std::io::Result<()> {
        let removed = std::fs::remove_file(self.published_path(pack_id));
        self.index.changed();
        match removed {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The index of the manifests this device serves: the kept one, or read now from the sealed
    /// manifests (published ones, then copied ones) and kept unless they changed meanwhile.
    fn index(&self) -> Arc<ManifestIndex> {
        let generation = {
            let state = self
                .index
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(index) = &state.index {
                return Arc::clone(index);
            }
            state.generation
        };
        let index = Arc::new(self.read_index());
        let mut state = self
            .index
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.generation == generation {
            state.index = Some(Arc::clone(&index));
        }
        index
    }

    fn read_index(&self) -> ManifestIndex {
        let mut index = ManifestIndex::default();
        let mut read = 0_usize;
        for folder in [
            self.manifests.clone(),
            self.manifests.join(COPIED_PACK_DIRECTORY),
        ] {
            let Ok(entries) = std::fs::read_dir(folder) else {
                continue;
            };
            for entry in entries.flatten() {
                if read >= MAX_INDEXED_MANIFESTS {
                    return index;
                }
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("manifest") {
                    continue;
                }
                let Some(bytes) = self.manifest_at(&path) else {
                    continue;
                };
                read += 1;
                if let Ok(manifest) = decode_canonical_body::<StickerPackManifest>(&bytes) {
                    index.stickers.extend(
                        manifest
                            .unsigned
                            .stickers
                            .as_slice()
                            .iter()
                            .map(|entry| entry.sticker_id),
                    );
                }
                index
                    .manifests
                    .insert(*blake3::hash(&bytes).as_bytes(), path);
            }
        }
        index
    }

    /// The opened manifest at `path`, when it opens and fits.
    fn manifest_at(&self, path: &Path) -> Option<Vec<u8>> {
        #[cfg(test)]
        MANIFEST_OPENS.with(|opens| opens.set(opens.get() + 1));
        let bytes = self.files.read(path, PACK_MANIFEST_FILE_PURPOSE).ok()??;
        (!bytes.is_empty() && bytes.len() <= STICKER_PACK_MANIFEST_BYTES).then(|| bytes.to_vec())
    }

    /// The public item `kind` / `hash` names, if this device serves it:
    /// opened in memory and re-hashed before it is answered.
    #[must_use]
    pub fn public_item(&self, kind: StickerPackItemKind, hash: &[u8; 32]) -> Option<Vec<u8>> {
        let index = self.index();
        if kind == StickerPackItemKind::MANIFEST {
            return self
                .manifest_at(index.manifests.get(hash)?)
                .filter(|bytes| blake3::hash(bytes).as_bytes() == hash);
        }
        if kind != StickerPackItemKind::STICKER || !index.stickers.contains(hash) {
            return None;
        }
        self.sticker(hash, STICKER_PACK_ITEM_MAX_BYTES)
    }

    /// Keeps a copied public pack's manifest, sealed, so this device serves
    /// the pack to later copiers too.
    pub fn keep_copied_manifest(&self, bytes: &[u8]) -> std::io::Result<()> {
        let folder = self.manifests.join(COPIED_PACK_DIRECTORY);
        std::fs::create_dir_all(&folder)?;
        let name = hex(blake3::hash(bytes).as_bytes());
        let written = self.files.write(
            &folder.join(format!("{name}.manifest")),
            PACK_MANIFEST_FILE_PURPOSE,
            bytes,
        );
        self.index.changed();
        written
    }

    /// Forgets a copied public pack: this device no longer serves it.
    pub fn forget_copied_manifest(&self, manifest_hash: &[u8; 32]) -> std::io::Result<()> {
        let path = self
            .manifests
            .join(COPIED_PACK_DIRECTORY)
            .join(format!("{}.manifest", hex(manifest_hash)));
        let removed = std::fs::remove_file(path);
        self.index.changed();
        match removed {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

fn hex(bytes: &[u8; 32]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

/// The mark that a sticker file is the received messages' own ([`StickerPackFolders`]).
const RECEIVED_ORIGIN: &str = "origin";
/// The mark that the person stored as their own a file that was the received messages' alone.
const RECEIVED_ADOPTED: &str = "adopted";
/// The mark that the person is previewing as their own a file that was the received messages'
/// alone: neither theirs nor the person's until the save or the cancel.
const RECEIVED_PENDING: &str = "pending";

/// One lock for every process's view of the received-sticker marks and the files they keep:
/// a mark and its write, and a check and its removal, never interleave.
fn received_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn touch(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map(drop)
}

/// A folder's entries; a folder not there yet has none.
fn read_dir_or_empty(path: &Path) -> std::io::Result<Vec<std::io::Result<std::fs::DirEntry>>> {
    match std::fs::read_dir(path) {
        Ok(entries) => Ok(entries.collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Removes a file or a folder, whichever `path` is.
fn remove_path(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        remove_if_present(path)
    }
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether a sticker's mark folder names at least one delivery.
fn has_delivery_marks(marks: &Path) -> bool {
    std::fs::read_dir(marks).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| decode_delivery(&entry.file_name().to_string_lossy()).is_some())
    })
}

/// A delivery mark's id: lowercase hex, never the `origin`, `adopted` or `pending` mark.
fn decode_delivery(text: &str) -> Option<Vec<u8>> {
    data_encoding::HEXLOWER
        .decode(text.as_bytes())
        .ok()
        .filter(|bytes| !bytes.is_empty())
}

fn decode_hex32(text: &str) -> Option<[u8; 32]> {
    data_encoding::HEXLOWER
        .decode(text.as_bytes())
        .ok()?
        .try_into()
        .ok()
}

/// Per-peer and global request and byte budgets over a sliding minute.
#[derive(Default)]
struct ServeBudget {
    peers: HashMap<IrohEndpointId, (Instant, u32, u64)>,
    global: Option<(Instant, u64)>,
}

impl ServeBudget {
    /// Whether `peer` may ask one more request now.
    fn admit_request(&mut self, peer: IrohEndpointId, now: Instant) -> bool {
        if self.peers.len() >= MAX_BUDGET_PEERS && !self.peers.contains_key(&peer) {
            self.peers
                .retain(|_, (start, _, _)| now.duration_since(*start) < BUDGET_WINDOW);
            if self.peers.len() >= MAX_BUDGET_PEERS {
                return false;
            }
        }
        let entry = self.peers.entry(peer).or_insert((now, 0, 0));
        if now.duration_since(entry.0) >= BUDGET_WINDOW {
            *entry = (now, 0, 0);
        }
        if entry.1 >= PEER_REQUESTS_PER_MINUTE {
            return false;
        }
        entry.1 += 1;
        true
    }

    /// Whether `peer` may be sent `bytes` more now; charges them when so.
    fn admit_bytes(&mut self, peer: IrohEndpointId, bytes: u64, now: Instant) -> bool {
        let global = self.global.get_or_insert((now, 0));
        if now.duration_since(global.0) >= BUDGET_WINDOW {
            *global = (now, 0);
        }
        let Some(entry) = self.peers.get_mut(&peer) else {
            return false;
        };
        if entry.2 + bytes > PEER_BYTES_PER_MINUTE || global.1 + bytes > GLOBAL_BYTES_PER_MINUTE {
            return false;
        }
        entry.2 += bytes;
        global.1 += bytes;
        true
    }
}

/// The `/hub/sticker-pack/1` responder.
pub(crate) struct StickerPackHandler {
    app: Arc<HubApp>,
    budget: Mutex<ServeBudget>,
}

impl std::fmt::Debug for StickerPackHandler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StickerPackHandler")
            .finish_non_exhaustive()
    }
}

impl StickerPackHandler {
    pub(crate) fn new(app: Arc<HubApp>) -> Self {
        Self {
            app,
            budget: Mutex::new(ServeBudget::default()),
        }
    }

    async fn serve(&self, connection: HubConnection) -> std::io::Result<()> {
        let peer = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(|_| std::io::Error::other("sticker pack: accept stream"))?;
        let request: StickerPackRequest = read_wire_body(stream.recv_mut(), ITEM_TIMEOUT)
            .await
            .map_err(|_| std::io::Error::other("sticker pack: decode request"))?;
        stream
            .require_request_end(ITEM_TIMEOUT)
            .await
            .map_err(|_| std::io::Error::other("sticker pack: finish request"))?;
        let now = Instant::now();
        let admitted = self
            .budget
            .lock()
            .map(|mut budget| budget.admit_request(peer, now))
            .unwrap_or(false);
        let item = if admitted {
            let work = self
                .app
                .responder_work
                .admit(crate::responder_work::ResponderProtocol::StickerPack)
                .await
                .ok_or_else(|| std::io::Error::other("sticker pack: admit responder"))?;
            let app = Arc::clone(&self.app);
            let item = tokio::task::spawn_blocking(move || {
                // A personal sound is served from the account's library alone.
                if request.kind == StickerPackItemKind::PERSONAL_SOUND {
                    app.served_personal_sound(&request.hash)
                } else {
                    StickerPackFolders::of(&app).public_item(request.kind, &request.hash)
                }
            })
            .await
            .ok()
            .flatten();
            drop(work);
            item.filter(|bytes| {
                self.budget
                    .lock()
                    .map(|mut budget| budget.admit_bytes(peer, bytes.len() as u64, now))
                    .unwrap_or(false)
            })
        } else {
            None
        };
        let response = StickerPackResponse {
            version: WireVersion::new(),
            item: item.and_then(|bytes| BoundedBytes::new(bytes).ok()),
            ext: Default::default(),
        };
        write_wire_body(stream.send_mut(), &response, ITEM_TIMEOUT)
            .await
            .map_err(|_| std::io::Error::other("sticker pack: write response"))?;
        stream
            .finish_response(ITEM_TIMEOUT)
            .await
            .map_err(|_| std::io::Error::other("sticker pack: finish response"))?;
        Ok(())
    }
}

impl HubProtocolHandler for StickerPackHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        self.serve(connection)
            .await
            .map_err(ProtocolAcceptError::from_err)
    }
}

/// Asks one peer for one item.
async fn ask(
    endpoint: &IrohEndpoint,
    peer: IrohEndpointAddr,
    kind: StickerPackItemKind,
    hash: [u8; 32],
    max_bytes: usize,
) -> Option<Vec<u8>> {
    tokio::time::timeout(ITEM_TIMEOUT, async {
        let connection = HubDialer::new(HubProtocol::StickerPack)
            .connect(endpoint, peer)
            .await
            .ok()?;
        let mut stream = connection.open_bi().await.ok()?;
        let request = StickerPackRequest {
            version: WireVersion::new(),
            kind,
            hash,
            ext: Default::default(),
        };
        write_wire_body(stream.send_mut(), &request, ITEM_TIMEOUT)
            .await
            .ok()?;
        stream.finish_request().ok()?;
        let response: StickerPackResponse =
            read_wire_body(stream.recv_mut(), ITEM_TIMEOUT).await.ok()?;
        let bytes = response.item?.as_slice().to_vec();
        (bytes.len() <= max_bytes && blake3::hash(&bytes).as_bytes() == &hash).then_some(bytes)
    })
    .await
    .ok()
    .flatten()
}

/// One way to reach a peer that might hold a pack.
pub trait StickerPackPeerDialer: Send + Sync {
    /// The item from `peer`, already hash-checked, or `None`.
    fn ask(
        &self,
        peer: &IrohEndpointAddr,
        kind: StickerPackItemKind,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> impl std::future::Future<Output = Option<Vec<u8>>> + Send;
}

/// The network: `/hub/sticker-pack/1` from this endpoint.
pub struct EndpointDialer(pub IrohEndpoint);

impl StickerPackPeerDialer for EndpointDialer {
    async fn ask(
        &self,
        peer: &IrohEndpointAddr,
        kind: StickerPackItemKind,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> Option<Vec<u8>> {
        ask(&self.0, peer.clone(), kind, hash, max_bytes).await
    }
}

/// A pack source asking known peers in order, the one that answered last
/// first: the author's devices, then the sender's, then connected members.
pub struct NetworkStickerPackPeers<D: StickerPackPeerDialer> {
    dialer: D,
    peers: Vec<IrohEndpointAddr>,
    last: Mutex<Option<usize>>,
    cancel: tokio_util::sync::CancellationToken,
}

impl<D: StickerPackPeerDialer> NetworkStickerPackPeers<D> {
    #[must_use]
    pub fn new(dialer: D, mut peers: Vec<IrohEndpointAddr>) -> Self {
        peers.truncate(MAX_PEERS_ASKED);
        Self {
            dialer,
            peers,
            last: Mutex::new(None),
            cancel: tokio_util::sync::CancellationToken::new(),
        }
    }

    /// Stops every request, the one in flight included, once `cancel` fires.
    #[must_use]
    pub fn with_cancel(mut self, cancel: tokio_util::sync::CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    async fn item(
        &self,
        kind: StickerPackItemKind,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> Result<Vec<u8>, StickerPackError> {
        let first = self.last.lock().ok().and_then(|last| *last);
        let order = first
            .into_iter()
            .chain((0..self.peers.len()).filter(|index| Some(*index) != first));
        let rounds = if kind != StickerPackItemKind::MANIFEST && !self.peers.is_empty() {
            2
        } else {
            1
        };
        for round in 0..rounds {
            if round > 0 {
                tokio::select! {
                    () = self.cancel.cancelled() => return Err(StickerPackError::Cancelled),
                    () = tokio::time::sleep(Duration::from_millis(400)) => {}
                }
            }
            for index in order.clone() {
                let asked = tokio::select! {
                    biased;
                    () = self.cancel.cancelled() => return Err(StickerPackError::Cancelled),
                    asked = self.dialer.ask(&self.peers[index], kind, hash, max_bytes) => asked,
                };
                if let Some(bytes) = asked {
                    if let Ok(mut last) = self.last.lock() {
                        *last = Some(index);
                    }
                    return Ok(bytes);
                }
            }
        }
        Err(StickerPackError::OwnerOffline)
    }
}

impl<D: StickerPackPeerDialer> NetworkStickerPackPeers<D> {
    /// "My sounds": the personal sound clip `hash`, at most `max_bytes`, from the first peer
    /// that serves it (hash-checked), or `None` when none does.
    pub async fn personal_sound(&self, hash: [u8; 32], max_bytes: usize) -> Option<Vec<u8>> {
        self.item(StickerPackItemKind::PERSONAL_SOUND, hash, max_bytes)
            .await
            .ok()
    }
}

impl<D: StickerPackPeerDialer> StickerPackPeers for NetworkStickerPackPeers<D> {
    async fn manifest(
        &self,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> Result<Vec<u8>, StickerPackError> {
        self.item(StickerPackItemKind::MANIFEST, hash, max_bytes)
            .await
    }
    async fn sticker(&self, id: [u8; 32], max_bytes: usize) -> Result<Vec<u8>, StickerPackError> {
        self.item(StickerPackItemKind::STICKER, id, max_bytes).await
    }
}

/// What this device holds first, then the network.
pub struct LocalThenNetwork<D: StickerPackPeerDialer> {
    pub local: StickerPackFolders,
    pub network: NetworkStickerPackPeers<D>,
}

impl<D: StickerPackPeerDialer> StickerPackPeers for LocalThenNetwork<D> {
    async fn manifest(
        &self,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> Result<Vec<u8>, StickerPackError> {
        if let Some(bytes) = self
            .local
            .public_item(StickerPackItemKind::MANIFEST, &hash)
            .filter(|bytes| bytes.len() <= max_bytes)
        {
            return Ok(bytes);
        }
        self.network.manifest(hash, max_bytes).await
    }
    async fn sticker(&self, id: [u8; 32], max_bytes: usize) -> Result<Vec<u8>, StickerPackError> {
        if let Some(bytes) = self.local.sticker(&id, max_bytes) {
            return Ok(bytes);
        }
        self.network.sticker(id, max_bytes).await
    }
}

impl HubApp {
    /// The peers that may hold the public pack `author` published, seen in
    /// a sticker `sender` sent (in Space `room_id`, when it came from one):
    /// the author's devices, then the sender's, then up to a few members of
    /// that Space this device is connected to. Known peers only, and never
    /// this device.
    pub fn sticker_pack_peers(
        self: &Arc<Self>,
        local_endpoint: IrohEndpointId,
        author: AccountId,
        sender: Option<AccountId>,
        room_id: Option<RoomId>,
    ) -> Vec<IrohEndpointAddr> {
        let mut accounts = vec![author];
        if let Some(sender) = sender.filter(|sender| *sender != author) {
            accounts.push(sender);
        }
        let mut found: Vec<IrohEndpointAddr> = Vec::new();
        let mut seen: Vec<IrohEndpointId> = vec![local_endpoint];
        let mut push = |endpoint: IrohEndpointId, address: Option<IrohEndpointAddr>| {
            if seen.contains(&endpoint) {
                return;
            }
            seen.push(endpoint);
            if let Some(address) = address.or_else(|| endpoint_addr_from_id(endpoint).ok()) {
                found.push(address);
            }
        };
        let local = self
            .store()
            .local_identity()
            .ok()
            .flatten()
            .map(|identity| identity.account_id());
        for account in &accounts {
            let manifest = if Some(*account) == local {
                self.current_manifest_authority(*account)
                    .ok()
                    .map(|authority| authority.manifest().clone())
            } else {
                local.and_then(|local| {
                    let (_, guard) = self
                        .store()
                        .peer_governance()
                        .snapshot_with_guard(local, *account)
                        .ok()?;
                    guard.current_manifest().cloned()
                })
            };
            for entry in manifest
                .iter()
                .flat_map(|manifest| manifest.id_body.active_devices.as_slice())
            {
                let address = local.and_then(|local| {
                    crate::profile_photo::provider_address(
                        self,
                        local,
                        *account,
                        entry.iroh_endpoint_id,
                    )
                    .ok()
                });
                push(entry.iroh_endpoint_id, address);
            }
        }
        if let Some(room_id) = room_id {
            for endpoint in self.scoped_rooms().sticker_pack_room_endpoints(
                room_id,
                &accounts,
                CONNECTED_MEMBERS_ASKED,
            ) {
                push(endpoint, None);
            }
        }
        found.truncate(MAX_PEERS_ASKED);
        found
    }
}

#[cfg(test)]
#[path = "sticker_pack_net_tests.rs"]
mod tests;

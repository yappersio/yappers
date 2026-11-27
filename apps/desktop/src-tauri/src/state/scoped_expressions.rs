//! Desktop state for personal stickers, the Space sticker pack and the
//! Space's GIPHY rating (test round 1, GIFs, design slices D5, D8 and D2).
//!
//! A personal sticker's canonical WebP lives in this account's data
//! directory under `expressions/stickers`, content-addressed by its BLAKE3
//! id, with its metadata kept by the frontend's account-scoped storage (the
//! same split design slice D8 describes). Importing the same picture twice
//! writes one file. The Space pack itself is authored by `hub-app`; this file
//! only maps its results and the sticker import errors to stable command
//! codes.

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::path::PathBuf;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hub_app::{STICKER_SOURCE_MAX_BYTES, import_sticker};
use hub_app::{StickerImportError, validate_sticker_bytes};
use hub_core::{
    giphy::GiphyRating,
    sticker::{STICKER_MAX_BYTES, StickerMarker, StickerTitle},
};
use serde::{Deserialize, Serialize};

use super::attachment_safety::{
    ReceivedAttachmentExpectedMetadata, ReceivedAttachmentFetchPurpose,
};
use super::scoped_spaces::{
    ScopedErrorKind, ScopedMessageSentResponse, decode_hex_32, map_scoped_projection_error,
    map_scoped_room_error, parse_scoped_channel_id, parse_scoped_operation_id,
    parse_scoped_room_id, scoped_invalid_input,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

use hub_app::{PACK_MANIFEST_DIRECTORY, STICKER_DIRECTORY};

/// A sticker's public pack, as the webview reads it from a message.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerPackRefDto {
    author: String,
    pack_id: String,
    manifest: String,
}

impl From<hub_core::sticker::StickerPackRef> for StickerPackRefDto {
    fn from(reference: hub_core::sticker::StickerPackRef) -> Self {
        Self {
            author: encode_id(reference.author.as_bytes()),
            pack_id: encode_id(&reference.pack_id.0),
            manifest: encode_id(&reference.manifest),
        }
    }
}

/// One sticker a public pack is published with.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishStickerInput {
    sticker_id: String,
    title: String,
    keywords: String,
}

/// A published pack: the hash its stickers' references name.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerPackPublishedDto {
    manifest_hash: String,
}

/// One sticker of a pack copied from its peers.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopiedPackStickerDto {
    sticker: ExpressionsStickerDto,
    keywords: String,
}

/// A pack copied from its peers into this account's sticker store; this
/// device now serves it too, until it is forgotten by `manifest_hash`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopiedStickerPackDto {
    title: String,
    manifest_hash: String,
    stickers: Vec<CopiedPackStickerDto>,
}

/// What the info sheet shows of a public pack before it is added: its
/// verified manifest's title and size.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerPackPreviewDto {
    title: String,
    sticker_count: usize,
}

/// A received sticker's public pack, as the webview names it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerPackSourceInput {
    author: String,
    pack_id: String,
    manifest: String,
    /// Who sent the sticker, a holder worth asking.
    sender: Option<String>,
    /// The Space it was seen in, whose governance knows the author's
    /// devices. Never sent to any peer.
    space_id: Option<String>,
}

/// The command code for one pack failure.
pub(super) fn sticker_pack_error(error: hub_app::StickerPackError) -> DesktopStateError {
    use hub_app::StickerPackError as E;
    DesktopStateError::Scoped(match error {
        E::OwnerOffline => ScopedErrorKind::StickerPackOwnerOffline,
        E::NewerVersion => ScopedErrorKind::StickerPackNewerVersion,
        E::Malformed => ScopedErrorKind::StickerInvalid,
        E::HashMismatch | E::UnknownSigner | E::BadSignature | E::StickerMismatch => {
            ScopedErrorKind::StickerPackUnsafe
        }
        E::Cancelled => ScopedErrorKind::StickerPackCancelled,
    })
}

/// One running pack copy: how far it is and the token that stops it.
struct PackCopyJob {
    done: std::sync::atomic::AtomicUsize,
    total: std::sync::atomic::AtomicUsize,
    cancel: hub_app::StickerPackCancel,
}

/// The most pack copies that run at once, every account together.
const MAX_PACK_COPY_JOBS: usize = 16;

/// The running pack copies by the id the webview chose for each.
fn pack_copy_jobs()
-> &'static std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<PackCopyJob>>> {
    static JOBS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<PackCopyJob>>>,
    > = std::sync::OnceLock::new();
    JOBS.get_or_init(Default::default)
}

/// Forgets a finished copy, however it ended.
struct PackCopyJobGuard(String);

impl Drop for PackCopyJobGuard {
    fn drop(&mut self) {
        if let Ok(mut jobs) = pack_copy_jobs().lock() {
            jobs.remove(&self.0);
        }
    }
}

/// A copy id the webview chose: 1 to 64 letters, digits or dashes.
fn valid_copy_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// How far one pack copy is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerPackCopyProgressDto {
    done: usize,
    total: usize,
}

/// Parses a pack id: exactly 16 bytes in lowercase hex.
fn parse_pack_id(value: &str) -> Result<hub_core::sticker::StickerPackId, DesktopStateError> {
    if value.len() != 32
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(scoped_invalid_input());
    }
    let mut bytes = [0_u8; 16];
    for (index, slot) in bytes.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|_| scoped_invalid_input())?;
    }
    Ok(hub_core::sticker::StickerPackId(bytes))
}

/// One imported personal sticker.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpressionsStickerDto {
    sticker_id: String,
    title: String,
    width: u16,
    height: u16,
    encoded_bytes: u64,
}

/// One live item of a Space's sticker pack.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedStickerPackItemDto {
    message_id: String,
    create_operation_id: String,
    origin_operation_id: String,
    title: String,
    width: u16,
    height: u16,
    sticker_id: String,
    created_at_ms: u64,
}

/// A Space's pack: whether the Space has enabled it, its live items and the
/// flood bound the UI shows as "N of 120".
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedExpressionsListResponse {
    enabled: bool,
    max_items: u32,
    items: Vec<ScopedStickerPackItemDto>,
}

/// A Space's GIPHY rating.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedGiphyRatingResponse {
    rating: &'static str,
}

/// Which sticker the composer picked.
#[derive(Debug, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum StickerSendInput {
    /// A personal sticker, stored in this account's sticker directory;
    /// `pack_id` names the public pack it was picked from, if any.
    Personal {
        sticker_id: String,
        title: String,
        #[serde(default)]
        pack_id: Option<String>,
    },
    /// A live item of the Space's pack, named by its create operation id.
    Space { pack_item: String },
}

/// Maps one import failure to the command code the UI shows.
pub(super) fn sticker_import_error(error: StickerImportError) -> DesktopStateError {
    DesktopStateError::Scoped(match error {
        StickerImportError::Invalid => ScopedErrorKind::StickerInvalid,
        StickerImportError::Animated => ScopedErrorKind::StickerAnimated,
        StickerImportError::TooLarge => ScopedErrorKind::StickerTooLarge,
    })
}

/// Parses a sticker id: exactly 32 bytes in lowercase hex.
pub(super) fn parse_sticker_id(value: &str) -> Result<[u8; 32], DesktopStateError> {
    decode_hex_32(value).ok_or_else(scoped_invalid_input)
}

impl DesktopState {
    fn sticker_root(&self) -> PathBuf {
        self.app.store().data_dir().join(STICKER_DIRECTORY)
    }

    fn pack_manifest_root(&self) -> PathBuf {
        self.app.store().data_dir().join(PACK_MANIFEST_DIRECTORY)
    }

    /// The reference a sticker sent from this account's pack `pack_id`
    /// carries: only when that pack is published (its signed manifest is
    /// stored here) and lists the sticker. A private pack never has one.
    pub(super) fn published_pack_ref(
        &self,
        pack_id: Option<&str>,
        sticker_id: &[u8; 32],
    ) -> Option<hub_core::sticker::StickerPackRef> {
        let pack_id = parse_pack_id(pack_id?).ok()?;
        let path = self
            .pack_manifest_root()
            .join(format!("{}.manifest", encode_id(&pack_id.0)));
        let bytes = std::fs::read(path).ok()?;
        let manifest: hub_core::sticker_pack::StickerPackManifest =
            hub_core::codec::decode_canonical_body(&bytes).ok()?;
        if manifest.unsigned.pack_id != pack_id
            || !manifest
                .unsigned
                .stickers
                .as_slice()
                .iter()
                .any(|entry| &entry.sticker_id == sticker_id)
        {
            return None;
        }
        Some(hub_app::sticker_pack_ref(
            &manifest,
            *blake3::hash(&bytes).as_bytes(),
        ))
    }

    /// Publishes this account's pack `pack_id`: signs its manifest with the
    /// device key and stores it, replacing an earlier one. Called whenever a
    /// public pack changes.
    pub async fn sticker_pack_publish(
        &self,
        pack_id: String,
        title: String,
        stickers: Vec<PublishStickerInput>,
    ) -> Result<StickerPackPublishedDto, DesktopStateError> {
        let pack = parse_pack_id(&pack_id)?;
        let mut held = Vec::with_capacity(stickers.len());
        for sticker in &stickers {
            held.push((
                self.expressions_sticker_bytes(&sticker.sticker_id)?,
                sticker,
            ));
        }
        let listed: Vec<_> = held
            .iter()
            .map(|(bytes, sticker)| hub_app::PublishedSticker {
                bytes,
                title: &sticker.title,
                keywords: &sticker.keywords,
            })
            .collect();
        let now = now_ms()?;
        let (device, _binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let account = device.identity().account_id();
        let signed = hub_app::sign_sticker_pack_manifest(
            device.signing_device(),
            account,
            pack,
            now,
            &title,
            &listed,
        );
        device.lock();
        let (_, bytes, hash) = signed.map_err(sticker_pack_error)?;
        let root = self.pack_manifest_root();
        std::fs::create_dir_all(&root)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let path = root.join(format!("{pack_id}.manifest"));
        let temporary = root.join(format!("{pack_id}.tmp"));
        std::fs::write(&temporary, &bytes)
            .and_then(|()| std::fs::rename(&temporary, &path))
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        Ok(StickerPackPublishedDto {
            manifest_hash: encode_id(&hash),
        })
    }

    /// Makes this account's pack `pack_id` private again: its manifest is
    /// deleted, so no later send carries a reference to it.
    pub fn sticker_pack_unpublish(&self, pack_id: &str) -> Result<(), DesktopStateError> {
        let pack = parse_pack_id(pack_id)?;
        let path = self
            .pack_manifest_root()
            .join(format!("{}.manifest", encode_id(&pack.0)));
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(DesktopStateError::Scoped(
                ScopedErrorKind::StorageUnavailable,
            )),
        }
    }

    /// The reference and the peers worth asking for the pack `source` names.
    async fn pack_source(
        &self,
        source: &StickerPackSourceInput,
        cancel: hub_app::StickerPackCancel,
    ) -> Result<
        (
            hub_core::sticker::StickerPackRef,
            Option<hub_core::ids::RoomId>,
            hub_app::LocalThenNetwork<hub_app::EndpointDialer>,
        ),
        DesktopStateError,
    > {
        let reference = hub_core::sticker::StickerPackRef {
            author: hub_core::ids::AccountId::from_bytes(
                decode_hex_32(&source.author).ok_or_else(scoped_invalid_input)?,
            ),
            pack_id: parse_pack_id(&source.pack_id)?,
            manifest: decode_hex_32(&source.manifest).ok_or_else(scoped_invalid_input)?,
        };
        let sender = source
            .sender
            .as_deref()
            .map(|sender| {
                decode_hex_32(sender)
                    .map(hub_core::ids::AccountId::from_bytes)
                    .ok_or_else(scoped_invalid_input)
            })
            .transpose()?;
        let room = source
            .space_id
            .as_deref()
            .map(parse_scoped_room_id)
            .transpose()?;
        let endpoint = self.network.lock().await.mailbox_endpoint();
        let local_endpoint = self
            .app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .map(|identity| identity.iroh_endpoint_id());
        let peers = match (&endpoint, local_endpoint) {
            (Some(_), Some(local)) => {
                self.app
                    .sticker_pack_peers(local, reference.author, sender, room)
            }
            _ => Vec::new(),
        };
        let folders = hub_app::StickerPackFolders::of(self.app.store().data_dir());
        let network = match endpoint {
            Some(endpoint) => {
                hub_app::NetworkStickerPackPeers::new(hub_app::EndpointDialer(endpoint), peers)
                    .with_cancel(cancel)
            }
            None => {
                return Err(DesktopStateError::Scoped(
                    ScopedErrorKind::StickerPackOwnerOffline,
                ));
            }
        };
        Ok((
            reference,
            room,
            hub_app::LocalThenNetwork {
                local: folders,
                network,
            },
        ))
    }

    /// The title and size of the public pack `source` names, from its
    /// manifest alone, verified against the reference and its author's
    /// device; nothing is stored.
    pub async fn sticker_pack_preview(
        &self,
        source: StickerPackSourceInput,
    ) -> Result<StickerPackPreviewDto, DesktopStateError> {
        use hub_app::StickerPackPeers as _;
        let (reference, room, peers) = self
            .pack_source(&source, hub_app::StickerPackCancel::new())
            .await?;
        let bytes = peers
            .manifest(
                reference.manifest,
                hub_core::sticker_pack::STICKER_PACK_MANIFEST_BYTES,
            )
            .await
            .map_err(sticker_pack_error)?;
        let app = std::sync::Arc::clone(&self.app);
        let manifest = hub_app::verify_sticker_pack_manifest(
            &bytes,
            &reference,
            |account, device, generation| {
                app.sticker_pack_signer_key(account, device, generation, room)
            },
        )
        .map_err(sticker_pack_error)?;
        Ok(StickerPackPreviewDto {
            title: manifest.unsigned.title.as_str().to_owned(),
            sticker_count: manifest.unsigned.stickers.as_slice().len(),
        })
    }

    /// Copies the public pack `source` names into this account's sticker
    /// store: the manifest verified against the reference and its author's
    /// device, then every missing sticker from this device, the author's
    /// devices, the sender's or connected members of the Space, each
    /// hash-checked and held to the received-sticker bounds. The copy is
    /// kept so this device serves the pack to later copiers.
    ///
    /// `copy_id` names the copy for [`Self::sticker_pack_copy_progress`] and
    /// [`Self::sticker_pack_copy_cancel`]; a cancel stops it between stickers
    /// and stops the request in flight, and nothing it fetched is kept.
    pub async fn sticker_pack_copy(
        &self,
        source: StickerPackSourceInput,
        copy_id: String,
    ) -> Result<CopiedStickerPackDto, DesktopStateError> {
        use std::sync::atomic::Ordering;
        if !valid_copy_id(&copy_id) {
            return Err(scoped_invalid_input());
        }
        let job = std::sync::Arc::new(PackCopyJob {
            done: Default::default(),
            total: Default::default(),
            cancel: hub_app::StickerPackCancel::new(),
        });
        {
            let mut jobs = pack_copy_jobs()
                .lock()
                .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::ExpressionsUnavailable))?;
            if jobs.len() >= MAX_PACK_COPY_JOBS || jobs.contains_key(&copy_id) {
                return Err(scoped_invalid_input());
            }
            jobs.insert(copy_id.clone(), std::sync::Arc::clone(&job));
        }
        let _guard = PackCopyJobGuard(copy_id);
        let (reference, room, peers) = self.pack_source(&source, job.cancel.clone()).await?;
        let root = self.sticker_root();
        let app = std::sync::Arc::clone(&self.app);
        let copied = hub_app::copy_sticker_pack(
            &peers,
            &reference,
            |account, device, generation| {
                app.sticker_pack_signer_key(account, device, generation, room)
            },
            |id| root.join(format!("{}.webp", encode_id(id))).exists(),
            |done, total| {
                job.total.store(total, Ordering::Relaxed);
                job.done.store(done, Ordering::Relaxed);
            },
            || job.cancel.is_cancelled(),
        )
        .await
        .map_err(sticker_pack_error)?
        .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StickerPackCancelled))?;
        if job.cancel.is_cancelled() {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::StickerPackCancelled,
            ));
        }
        for (_, bytes) in &copied.fetched {
            let sticker = import_sticker(bytes, "").map_err(sticker_import_error)?;
            self.store_sticker(&sticker)?;
        }
        peers
            .local
            .keep_copied_manifest(&copied.manifest_bytes)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let mut stickers = Vec::new();
        for entry in copied.manifest.unsigned.stickers.as_slice() {
            stickers.push(CopiedPackStickerDto {
                sticker: ExpressionsStickerDto {
                    sticker_id: encode_id(&entry.sticker_id),
                    title: entry.title.as_str().to_owned(),
                    width: entry.width,
                    height: entry.height,
                    encoded_bytes: u64::from(entry.bytes),
                },
                keywords: entry.keywords.as_str().to_owned(),
            });
        }
        Ok(CopiedStickerPackDto {
            title: copied.manifest.unsigned.title.as_str().to_owned(),
            manifest_hash: encode_id(&reference.manifest),
            stickers,
        })
    }

    /// How far the pack copy `copy_id` is; `None` once it ended or never began.
    #[must_use]
    pub fn sticker_pack_copy_progress(&self, copy_id: &str) -> Option<StickerPackCopyProgressDto> {
        use std::sync::atomic::Ordering;
        let jobs = pack_copy_jobs().lock().ok()?;
        let job = jobs.get(copy_id)?;
        Some(StickerPackCopyProgressDto {
            done: job.done.load(Ordering::Relaxed),
            total: job.total.load(Ordering::Relaxed),
        })
    }

    /// Stops the pack copy `copy_id`: between stickers, and the request in flight.
    pub fn sticker_pack_copy_cancel(&self, copy_id: &str) {
        if let Ok(jobs) = pack_copy_jobs().lock()
            && let Some(job) = jobs.get(copy_id)
        {
            job.cancel.cancel();
        }
    }

    /// Forgets a copied public pack: this device stops serving it.
    pub fn sticker_pack_forget(&self, manifest_hash: &str) -> Result<(), DesktopStateError> {
        let hash = decode_hex_32(manifest_hash).ok_or_else(scoped_invalid_input)?;
        hub_app::StickerPackFolders::of(self.app.store().data_dir())
            .forget_copied_manifest(&hash)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))
    }

    fn sticker_path(&self, sticker_id: &str) -> Result<PathBuf, DesktopStateError> {
        let id = parse_sticker_id(sticker_id)?;
        Ok(self.sticker_root().join(format!("{}.webp", encode_id(&id))))
    }

    /// Stores sticker `bytes` the renderer holds -- a picked picture (an
    /// animation as it is, a still one cropped to PNG), a built-in pack's, a
    /// received sticker's, or a linked pack's converted image -- as a
    /// personal sticker: a bounded decode, a fit inside 320 x 320 and a
    /// canonical WebP (which strips metadata), stored once by BLAKE3 id. Its
    /// title starts empty (review M10). A canonical sticker comes back unchanged, so a built-in sticker
    /// is sent exactly as the picker shows it. Blocking: a command runs it
    /// off the executor.
    pub fn expressions_store_sticker(
        &self,
        bytes: &[u8],
    ) -> Result<ExpressionsStickerDto, DesktopStateError> {
        if bytes.is_empty() || bytes.len() as u64 > STICKER_SOURCE_MAX_BYTES {
            return Err(DesktopStateError::Scoped(ScopedErrorKind::StickerTooLarge));
        }
        let sticker = import_sticker(bytes, "").map_err(sticker_import_error)?;
        self.store_sticker(&sticker)
    }

    /// Writes one canonical sticker to this account's sticker directory,
    /// once per identity.
    fn store_sticker(
        &self,
        sticker: &hub_app::ImportedSticker,
    ) -> Result<ExpressionsStickerDto, DesktopStateError> {
        let root = self.sticker_root();
        std::fs::create_dir_all(&root)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let path = root.join(format!("{}.webp", encode_id(&sticker.sticker_id)));
        if !path.exists() {
            // Write a sibling and rename, so a reader never sees half a
            // sticker and the same identity is one file.
            let temporary = root.join(format!("{}.tmp", encode_id(&sticker.sticker_id)));
            std::fs::write(&temporary, &sticker.bytes)
                .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
            if let Err(error) = std::fs::rename(&temporary, &path) {
                let _ = std::fs::remove_file(&temporary);
                if !path.exists() {
                    return Err(DesktopStateError::Scoped(
                        ScopedErrorKind::StorageUnavailable,
                    ));
                }
                tracing::debug!(?error, "sticker rename raced another import");
            }
        }
        Ok(ExpressionsStickerDto {
            sticker_id: encode_id(&sticker.sticker_id),
            title: sticker.title.as_str().to_owned(),
            width: sticker.width,
            height: sticker.height,
            encoded_bytes: sticker.bytes.len() as u64,
        })
    }

    /// Reads a personal sticker's canonical WebP for a picker tile.
    pub fn expressions_sticker_bytes(
        &self,
        sticker_id: &str,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let path = self.sticker_path(sticker_id)?;
        let bytes = std::fs::read(&path)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::ExpressionsUnavailable))?;
        if bytes.is_empty() || bytes.len() as u64 > STICKER_MAX_BYTES {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::ExpressionsUnavailable,
            ));
        }
        Ok(bytes)
    }

    /// Deletes a personal sticker's canonical file. Absent is fine: the
    /// frontend's metadata is the list, and a file already gone leaves
    /// nothing to remove.
    pub fn expressions_delete(&self, sticker_id: &str) -> Result<(), DesktopStateError> {
        let path = self.sticker_path(sticker_id)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(DesktopStateError::Scoped(
                ScopedErrorKind::StorageUnavailable,
            )),
        }
    }

    /// The Space's live sticker pack and whether it has a pack at all.
    pub async fn scoped_expressions_list(
        &self,
        space_id: &str,
    ) -> Result<ScopedExpressionsListResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(space_id)?;
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let scoped = self.app.scoped_rooms();
        let enabled = scoped
            .expressions_channel(room_id)
            .map_err(map_scoped_projection_error)?
            .is_some();
        let items = scoped
            .expressions_pack(device.signing_device(), room_id)
            .map_err(map_scoped_projection_error)?
            .into_iter()
            .map(|item| ScopedStickerPackItemDto {
                message_id: encode_id(item.message_id.as_bytes()),
                create_operation_id: encode_id(item.create_operation_id.as_bytes()),
                origin_operation_id: encode_id(item.origin_operation_id.as_bytes()),
                title: item.title,
                width: item.width,
                height: item.height,
                sticker_id: encode_id(&item.sticker_id),
                created_at_ms: item.created_at_ms,
            })
            .collect();
        Ok(ScopedExpressionsListResponse {
            enabled,
            max_items: hub_core::limits::SPACE_EXPRESSIONS_MAX_ITEMS as u32,
            items,
        })
    }

    /// One Space pack item's canonical WebP for a picker tile, fetched first
    /// when this device does not hold it yet.
    pub async fn scoped_expressions_item_bytes(
        &self,
        space_id: String,
        pack_item: String,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let pack_item = parse_scoped_operation_id(&pack_item)?;
        self.fetch_missing_pack_item(room_id, pack_item).await?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        self.app
            .scoped_rooms()
            .expressions_item_bytes(device.signing_device(), &blobs, room_id, pack_item)
            .await
            .map_err(map_scoped_room_error)
    }

    /// Fetches a Space pack item's file when this device does not hold it yet, as a picker
    /// tile and a send of that item both read it.
    async fn fetch_missing_pack_item(
        &self,
        room_id: hub_core::ids::RoomId,
        pack_item: hub_core::ids::RoomOperationId,
    ) -> Result<(), DesktopStateError> {
        let channel_id = self
            .app
            .scoped_rooms()
            .expressions_channel(room_id)
            .map_err(map_scoped_projection_error)?;
        if let Some(channel_id) = channel_id {
            self.fetch_missing_scoped_sticker(room_id, channel_id, pack_item)
                .await?;
        }
        Ok(())
    }

    /// Fetches a sticker message's one file when this device does not hold
    /// it yet, so a received sticker shows without anyone asking: it is
    /// bounded by `STICKER_MAX_BYTES` and is the member's own content, never
    /// a third party's, so no download setting or tap-to-load holds it back.
    /// The read that follows still checks it against the marker; a message
    /// that cannot be a sticker is left to that read's refusal.
    async fn fetch_missing_scoped_sticker(
        &self,
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
        create_operation_id: hub_core::ids::RoomOperationId,
    ) -> Result<(), DesktopStateError> {
        let attachment = {
            let device = self
                .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
                .await?;
            self.app.scoped_rooms().sticker_message_attachment(
                device.signing_device(),
                room_id,
                channel_id,
                create_operation_id,
            )
        };
        let Ok((_, attachment)) = attachment else {
            return Ok(());
        };
        if !matches!(
            attachment.state,
            hub_app::ScopedAttachmentState::NotDownloaded
                | hub_app::ScopedAttachmentState::Waiting(_)
        ) {
            return Ok(());
        }
        self.scoped_fetch_attachment(
            encode_id(room_id.as_bytes()),
            encode_id(channel_id.as_bytes()),
            encode_id(create_operation_id.as_bytes()),
            encode_id(attachment.origin_operation_id.as_bytes()),
            ReceivedAttachmentFetchPurpose::Automatic,
            ReceivedAttachmentExpectedMetadata {
                file_name: attachment.file_name,
                media_type: attachment.media_type,
                plaintext_bytes: attachment.plaintext_bytes,
            },
        )
        .await
        .map(|_| ())
    }

    /// One Space sticker message's canonical WebP (review H2), fetched first
    /// when this device does not hold it yet; refused as
    /// `expressions_unavailable` unless its bytes hash to the marker's id,
    /// so the row falls back to the ordinary attachment card.
    pub async fn scoped_sticker_bytes(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        self.fetch_missing_scoped_sticker(room_id, channel_id, create_operation_id)
            .await?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        self.app
            .scoped_rooms()
            .sticker_message_bytes(
                device.signing_device(),
                &blobs,
                room_id,
                channel_id,
                create_operation_id,
            )
            .await
            .map(|(bytes, _)| bytes)
            .map_err(map_scoped_room_error)
    }

    /// Sends a personal sticker or a Space pack item as its own message.
    pub async fn scoped_send_sticker(
        &self,
        space_id: String,
        channel_id: String,
        sticker: StickerSendInput,
        reply_to: Option<String>,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let reply_to = reply_to
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        // Real-network rank 46: a pack item sent before its picker tile loaded is not held
        // here yet; fetch it first, as the tile does, instead of failing the send.
        let sticker = match sticker {
            StickerSendInput::Space { pack_item } => {
                let parsed = parse_scoped_operation_id(&pack_item)?;
                self.fetch_missing_pack_item(room_id, parsed).await?;
                StickerSendInput::Space { pack_item }
            }
            personal => personal,
        };
        let now = now_ms()?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let scoped = self.app.scoped_rooms();
        let result = match sticker {
            StickerSendInput::Personal {
                sticker_id,
                title,
                pack_id,
            } => {
                let bytes = self.expressions_sticker_bytes(&sticker_id);
                match bytes {
                    Ok(bytes) => {
                        let pack = self.published_pack_ref(
                            pack_id.as_deref(),
                            blake3::hash(&bytes).as_bytes(),
                        );
                        let marker = personal_marker(&bytes, &title, pack)?;
                        scoped
                            .send_sticker(
                                device.signing_device(),
                                &blobs,
                                room_id,
                                channel_id,
                                bytes,
                                marker,
                                reply_to,
                                now,
                            )
                            .await
                    }
                    Err(error) => {
                        device.lock();
                        return Err(error);
                    }
                }
            }
            StickerSendInput::Space { pack_item } => {
                let pack_item = parse_scoped_operation_id(&pack_item)?;
                scoped
                    .send_pack_sticker(
                        device.signing_device(),
                        &blobs,
                        room_id,
                        channel_id,
                        pack_item,
                        reply_to,
                        now,
                    )
                    .await
            }
        };
        let _operation = self.operations.write().await;
        let current = self.device_binding_is_current(&binding, &device);
        device.lock();
        if !current {
            return Err(scoped_stale_binding());
        }
        let sent = result.map_err(map_scoped_room_error)?;
        let _ = self
            .app
            .scoped_rooms()
            .set_typing(room_id, channel_id, false);
        Ok(ScopedMessageSentResponse::new(sent))
    }

    /// Adds one personal sticker to the Space's pack, enabling the pack's
    /// channel when this device may create channels.
    pub async fn scoped_expressions_add(
        &self,
        space_id: String,
        sticker_id: String,
        title: String,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let bytes = self.expressions_sticker_bytes(&sticker_id)?;
        let marker = personal_marker(&bytes, &title, None)?;
        let now = now_ms()?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let result = self
            .app
            .scoped_rooms()
            .expressions_add_sticker(device.signing_device(), &blobs, room_id, bytes, marker, now)
            .await;
        let _operation = self.operations.write().await;
        let current = self.device_binding_is_current(&binding, &device);
        device.lock();
        if !current {
            return Err(scoped_stale_binding());
        }
        let sent = result.map_err(map_scoped_room_error)?;
        Ok(ScopedMessageSentResponse::new(sent))
    }

    /// Removes one item from the Space's pack by deleting its message.
    pub async fn scoped_expressions_remove(
        &self,
        space_id: String,
        pack_item: String,
    ) -> Result<String, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let pack_item = parse_scoped_operation_id(&pack_item)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let operation = self
            .app
            .scoped_rooms()
            .expressions_remove_sticker(device.signing_device(), room_id, pack_item, now)
            .map_err(map_scoped_room_error)?;
        Ok(encode_id(operation.as_bytes()))
    }

    /// The Space's current GIPHY rating.
    pub async fn scoped_giphy_rating(
        &self,
        space_id: &str,
    ) -> Result<ScopedGiphyRatingResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(space_id)?;
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let _ = device;
        let rating = self
            .app
            .scoped_rooms()
            .giphy_rating(room_id)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedGiphyRatingResponse {
            rating: rating.as_api_value(),
        })
    }

    /// Changes the Space's GIPHY rating; needs `manage_space`.
    pub async fn scoped_giphy_rating_set(
        &self,
        space_id: String,
        rating: String,
    ) -> Result<String, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let rating = match rating.as_str() {
            "g" => GiphyRating::G,
            "pg" => GiphyRating::PG,
            "pg-13" => GiphyRating::PG_13,
            _ => return Err(scoped_invalid_input()),
        };
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let operation = hub_app::run_store_work(|| {
            self.app
                .scoped_rooms()
                .set_giphy_rating(device.signing_device(), room_id, rating, now)
        })
        .map_err(map_scoped_room_error)?;
        Ok(encode_id(operation.as_bytes()))
    }
}

/// The marker for personal sticker `bytes`: the caller's title, the decoded
/// dimensions and BLAKE3 of the canonical file, never a claim the bytes do
/// not support, and the reference of the public pack it was sent from.
pub(super) fn personal_marker(
    bytes: &[u8],
    title: &str,
    pack: Option<hub_core::sticker::StickerPackRef>,
) -> Result<StickerMarker, DesktopStateError> {
    let (width, height) = validate_sticker_bytes(bytes).map_err(sticker_import_error)?;
    Ok(StickerMarker {
        title: StickerTitle::sanitized(title),
        width,
        height,
        sticker_id: *blake3::hash(bytes).as_bytes(),
        pack_item: None,
        ext: hub_core::sticker::StickerMarkerExt {
            pack,
            ..Default::default()
        },
    })
}

/// The `scoped_stale_binding` every scoped write answers after a device
/// switch raced it.
fn scoped_stale_binding() -> DesktopStateError {
    super::scoped_spaces::scoped_stale_binding()
}

#[cfg(test)]
mod tests {
    use super::StickerSendInput;

    /// A 1 x 1 RGBA PNG.
    const PNG: [u8; 70] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15,
        0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    /// Review M10: a stored sticker's name starts empty and the person
    /// gives one.
    #[test]
    fn a_stored_sticker_starts_without_a_name() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        let stored = state.expressions_store_sticker(&PNG).unwrap();
        assert_eq!(stored.title, "");
    }

    /// Every sticker of every pack bundled with the app is already a
    /// canonical sticker, so it is stored and sent exactly as the picker
    /// shows it; a file with metadata is stored as its clean form.
    #[test]
    fn every_bundled_sticker_is_canonical_and_stores_as_it_is() {
        let packs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/assets/stickers");
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        let mut seen = 0;
        for pack in std::fs::read_dir(&packs).unwrap() {
            for file in std::fs::read_dir(pack.unwrap().path()).unwrap() {
                let path = file.unwrap().path();
                if path.extension().and_then(|value| value.to_str()) != Some("webp") {
                    continue;
                }
                let bytes = std::fs::read(&path).unwrap();
                let stored = state
                    .expressions_store_sticker(&bytes)
                    .unwrap_or_else(|error| {
                        panic!("{} is not canonical: {error:?}", path.display())
                    });
                assert_eq!(
                    stored.sticker_id,
                    crate::state::encode_id(blake3::hash(&bytes).as_bytes())
                );
                assert_eq!(
                    state.expressions_sticker_bytes(&stored.sticker_id).unwrap(),
                    bytes
                );
                seen += 1;
            }
        }
        assert!(seen > 0, "no bundled stickers under {}", packs.display());
        let mut metadata = std::fs::read(packs.join("yappers-test/bounce.webp")).unwrap();
        metadata.extend_from_slice(b"EXIF\x04\0\0\0meta");
        let riff = u32::try_from(metadata.len() - 8).unwrap();
        metadata[4..8].copy_from_slice(&riff.to_le_bytes());
        let cleaned = state.expressions_store_sticker(&metadata).unwrap();
        assert_ne!(
            cleaned.sticker_id,
            crate::state::encode_id(blake3::hash(&metadata).as_bytes())
        );
    }

    #[test]
    fn the_sticker_input_takes_the_bridge_s_camel_case_fields() {
        let personal: StickerSendInput = serde_json::from_value(serde_json::json!({
            "kind": "personal",
            "stickerId": "a".repeat(64),
            "title": "wave",
        }))
        .expect("personal sticker input");
        assert!(matches!(
            personal,
            StickerSendInput::Personal { sticker_id, title, pack_id: None }
                if sticker_id == "a".repeat(64) && title == "wave"
        ));
        let space: StickerSendInput = serde_json::from_value(serde_json::json!({
            "kind": "space",
            "packItem": "b".repeat(64),
        }))
        .expect("Space sticker input");
        assert!(matches!(
            space,
            StickerSendInput::Space { pack_item } if pack_item == "b".repeat(64)
        ));
    }
}

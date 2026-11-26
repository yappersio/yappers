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
use std::path::Path;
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

/// The account-local directory holding canonical sticker WebP files.
const STICKER_DIRECTORY: &str = "expressions/stickers";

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
    /// A personal sticker, stored in this account's sticker directory.
    Personal { sticker_id: String, title: String },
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

    fn sticker_path(&self, sticker_id: &str) -> Result<PathBuf, DesktopStateError> {
        let id = parse_sticker_id(sticker_id)?;
        Ok(self.sticker_root().join(format!("{}.webp", encode_id(&id))))
    }

    /// Imports the picture at `source_path` as a personal sticker: a fresh
    /// bounded decode, an orientation, a fit inside 320 x 320 and a lossless
    /// WebP re-encode (which strips metadata), stored once by BLAKE3 id. Its
    /// title starts empty. Blocking: a command runs it off the executor.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn expressions_import(
        &self,
        source_path: &Path,
    ) -> Result<ExpressionsStickerDto, DesktopStateError> {
        let size = std::fs::metadata(source_path)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StickerInvalid))?
            .len();
        if size == 0 || size > STICKER_SOURCE_MAX_BYTES {
            return Err(DesktopStateError::Scoped(ScopedErrorKind::StickerTooLarge));
        }
        let bytes = std::fs::read(source_path)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StickerInvalid))?;
        // Review M10: never the file name, which can carry a capture time
        // or a place; the person names the sticker in the manager.
        let sticker = import_sticker(&bytes, "").map_err(sticker_import_error)?;
        self.store_sticker(&sticker)
    }

    /// Stores sticker `bytes` the renderer already holds -- a built-in
    /// pack's, a received sticker's, or a linked pack's converted image --
    /// as a personal sticker, through the same import pipeline as a picked
    /// file. A canonical sticker comes back unchanged, so a built-in sticker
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
            StickerSendInput::Personal { sticker_id, title } => {
                let bytes = self.expressions_sticker_bytes(&sticker_id);
                match bytes {
                    Ok(bytes) => {
                        let marker = personal_marker(&bytes, &title)?;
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
        let marker = personal_marker(&bytes, &title)?;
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
/// not support.
pub(super) fn personal_marker(
    bytes: &[u8],
    title: &str,
) -> Result<StickerMarker, DesktopStateError> {
    let (width, height) = validate_sticker_bytes(bytes).map_err(sticker_import_error)?;
    Ok(StickerMarker {
        title: StickerTitle::sanitized(title),
        width,
        height,
        sticker_id: *blake3::hash(bytes).as_bytes(),
        pack_item: None,
        ext: Default::default(),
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
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    const PNG: [u8; 70] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15,
        0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    /// Review M10: the import never names a sticker after its source file,
    /// whose name can carry a capture time or a place; the name starts empty
    /// and the person gives one.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn an_imported_sticker_never_takes_its_file_name() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        let source = directory.path().join("IMG_home_front_door.png");
        std::fs::write(&source, PNG).unwrap();
        let imported = state.expressions_import(&source).unwrap();
        assert_eq!(imported.title, "");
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
            StickerSendInput::Personal { sticker_id, title }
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

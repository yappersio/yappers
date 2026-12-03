//! The account's one plaintext sticker store.
//!
//! A sticker's identity is BLAKE3 of its canonical WebP
//! ([`hub_core::sticker::StickerMarker::sticker_id`]). Personal stickers,
//! installed pack stickers and received stickers all live in the same sealed,
//! content-addressed folder ([`crate::STICKER_DIRECTORY`]), so one identity is
//! one file whichever chat or pack first brought it. A read re-hashes the
//! opened bytes against the id; a mismatching file is no sticker and is
//! replaced by the next checked write.
//!
//! **Privacy trade-off.** The owner chose local rendering over fetching, so a
//! serving peer can infer that the receiver already had a sticker from the
//! missing fetch. Nothing on the wire says so; the inference is the absence
//! of a request.

use hub_core::sticker::STICKER_MAX_BYTES;

use crate::{HubApp, StickerPackFolders};

/// The verified plaintext of local sticker `sticker_id`, if this account holds
/// one.
#[must_use]
pub fn local_sticker_bytes(app: &HubApp, sticker_id: &[u8; 32]) -> Option<Vec<u8>> {
    StickerPackFolders::of(app).sticker(sticker_id, STICKER_MAX_BYTES as usize)
}

/// Keeps canonical sticker `bytes` in the shared store, once per identity.
/// The bytes are sealed at rest like every other local sticker. A file already
/// at the identity's path is kept only when it opens and re-hashes to the
/// identity; otherwise the checked bytes replace it.
pub fn store_local_sticker(app: &HubApp, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
    StickerPackFolders::of(app).write_sticker(bytes)
}

/// Keeps a received message's checked sticker `bytes` in the shared store for good: the mark
/// goes first, so a personal delete or a forward's cleanup racing it never removes the file
/// once the message has let its own ciphertext go
/// ([`StickerPackFolders::remove_sticker`]).
pub(crate) fn store_received_sticker(app: &HubApp, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
    let folders = StickerPackFolders::of(app);
    folders.keep_for_received(blake3::hash(bytes).as_bytes())?;
    folders.write_sticker(bytes)
}

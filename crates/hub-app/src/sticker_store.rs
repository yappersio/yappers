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

/// Keeps the checked sticker `bytes` of the received message delivered as `delivery` in the
/// shared store while that message needs it ([`StickerPackFolders::write_received_sticker`]).
pub(crate) fn store_received_sticker(
    app: &HubApp,
    bytes: &[u8],
    delivery: hub_core::ids::DeliveryId,
) -> std::io::Result<[u8; 32]> {
    StickerPackFolders::of(app).write_received_sticker(bytes, delivery.as_bytes())
}

/// Drops the received-sticker marks of messages `local_account`'s archive no longer holds as
/// incoming (expired, deleted, cleared, a removed friend's), and the sticker files only they
/// kept. An archive read that fails keeps the mark. Run by the DM file maintenance after every
/// pass and at start.
pub(crate) fn sweep_received_stickers(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
) -> std::io::Result<usize> {
    let archive = app.store().message_archive();
    StickerPackFolders::of(app).sweep_received(|delivery| {
        let Ok(delivery) = <[u8; hub_core::ids::DeliveryId::BYTE_LEN]>::try_from(delivery) else {
            return false;
        };
        archive
            .message(
                local_account,
                hub_core::ids::DeliveryId::from_bytes(delivery),
            )
            .map_or(true, |message| {
                message.is_some_and(|message| {
                    message.direction() == hub_crypto::LocalMessageDirection::Incoming
                })
            })
    })
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{AccountId, DeliveryId};

    use crate::{HubApp, StickerPackFolders};

    fn sticker(shade: u8) -> Vec<u8> {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 40, 90, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        crate::import_sticker(&png, "dot").unwrap().bytes
    }

    /// Round-2 review: a received DM sticker whose message expired (a disappearing DM, or one
    /// deleted, cleared or a removed friend's: the archive no longer holds it) leaves no
    /// plaintext behind; a sticker the person also keeps as their own stays.
    #[test]
    fn an_expired_received_sticker_is_deleted() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let local = AccountId::from_bytes([7; 32]);
        let folders = StickerPackFolders::of(&app);
        let expired = sticker(10);
        let kept = sticker(20);
        let expired_id = super::store_received_sticker(
            &app,
            &expired,
            DeliveryId::from_bytes([1; DeliveryId::BYTE_LEN]),
        )
        .unwrap();
        let kept_id = super::store_received_sticker(
            &app,
            &kept,
            DeliveryId::from_bytes([2; DeliveryId::BYTE_LEN]),
        )
        .unwrap();
        folders.adopt_sticker(&kept_id).unwrap();
        // A personal delete while the message still needs the file keeps it for the message.
        assert!(!folders.remove_sticker(&expired_id).unwrap());
        assert!(folders.sticker(&expired_id, expired.len()).is_some());

        // Neither message is archived any more (the disappearing DM expired).
        assert_eq!(super::sweep_received_stickers(&app, local).unwrap(), 1);
        assert_eq!(
            folders.sticker(&expired_id, expired.len()),
            None,
            "the expired sticker went"
        );
        assert!(!folders.kept_for_received(&expired_id));
        assert_eq!(
            folders.sticker(&kept_id, kept.len()),
            Some(kept),
            "an own sticker stays"
        );
        assert_eq!(super::sweep_received_stickers(&app, local).unwrap(), 0);
    }
}

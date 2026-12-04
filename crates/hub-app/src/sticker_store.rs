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

/// Keeps a Space sticker message's checked `bytes` in the shared store
/// ([`StickerPackFolders::write_space_sticker`]).
pub(crate) fn store_space_sticker(app: &HubApp, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
    StickerPackFolders::of(app).write_space_sticker(bytes)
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

/// Which received-sticker marks a sweep reads ([`sweep_received_stickers`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum ReceivedStickerSweep<'a> {
    /// Every mark: the DM file maintenance's start-time pass.
    Every,
    /// Only these deliveries' marks: incoming messages whose archived files went since the
    /// last pass ([`hub_store::ContentPinRepository::take_removed_incoming_dm_deliveries`]).
    Deliveries(&'a [hub_core::ids::DeliveryId]),
}

/// Notes that the received message delivered as `delivery` shows sticker `id`, already in the
/// shared store ([`StickerPackFolders::note_received_sticker`]).
pub(crate) fn note_received_sticker(
    app: &HubApp,
    id: &[u8; 32],
    delivery: hub_core::ids::DeliveryId,
) -> std::io::Result<()> {
    StickerPackFolders::of(app).note_received_sticker(id, delivery.as_bytes())
}

/// Drops the received-sticker marks of messages `local_account`'s archive no longer holds as
/// incoming (expired, deleted, cleared, a removed friend's), and the sticker files only they
/// kept, reading the marks `sweep` names. An archive read that fails keeps the mark.
pub(crate) fn sweep_received_stickers(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    sweep: ReceivedStickerSweep<'_>,
) -> std::io::Result<usize> {
    let archive = app.store().message_archive();
    let still_needed = |delivery: &[u8]| {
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
    };
    let folders = StickerPackFolders::of(app);
    match sweep {
        ReceivedStickerSweep::Every => folders.sweep_received(still_needed),
        ReceivedStickerSweep::Deliveries(deliveries) => folders.sweep_received_deliveries(
            &deliveries
                .iter()
                .map(|delivery| delivery.as_bytes().as_slice())
                .collect::<Vec<_>>(),
            still_needed,
        ),
    }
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
        assert_eq!(
            folders.store_personal_sticker(&kept).unwrap(),
            (kept_id, false)
        );
        // A personal delete while the message still needs the file keeps it for the message.
        assert!(!folders.remove_sticker(&expired_id).unwrap());
        assert!(folders.sticker(&expired_id, expired.len()).is_some());

        // Neither message is archived any more (the disappearing DM expired).
        assert_eq!(
            super::sweep_received_stickers(&app, local, super::ReceivedStickerSweep::Every)
                .unwrap(),
            1
        );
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
        assert_eq!(
            super::sweep_received_stickers(&app, local, super::ReceivedStickerSweep::Every)
                .unwrap(),
            0
        );
    }

    /// Review M1: after the start-time pass, a sweep reads the marks of the deliveries that
    /// went and no other: one delivery, one mark read, however many marks there are.
    #[test]
    fn a_delivery_sweep_reads_only_its_own_mark() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let folders = StickerPackFolders::of(&app);
        let stickers = (0..5).map(|shade| sticker(shade * 30)).collect::<Vec<_>>();
        let ids = stickers
            .iter()
            .enumerate()
            .map(|(index, bytes)| {
                folders
                    .write_received_sticker(bytes, &[index as u8 + 1; DeliveryId::BYTE_LEN])
                    .unwrap()
            })
            .collect::<Vec<_>>();
        let reads = std::cell::Cell::new(0);
        let gone = [3_u8; DeliveryId::BYTE_LEN];
        let unknown = [9_u8; DeliveryId::BYTE_LEN];
        let removed = folders
            .sweep_received_deliveries(&[gone.as_slice(), unknown.as_slice()], |_| {
                reads.set(reads.get() + 1);
                false
            })
            .unwrap();
        assert_eq!(removed, 1);
        assert_eq!(reads.get(), 1, "one delivery that went reads one mark");
        assert_eq!(folders.sticker(&ids[2], stickers[2].len()), None);
        for index in [0, 1, 3, 4] {
            assert!(folders.kept_for_received(&ids[index]));
        }

        // The start-time pass reads every mark that is left.
        reads.set(0);
        folders
            .sweep_received(|_| {
                reads.set(reads.get() + 1);
                true
            })
            .unwrap();
        assert_eq!(reads.get(), 4);
    }

    /// Review M1: the cleanup pass sweeps the stickers of the incoming DMs whose archived files
    /// went, found through the store's queue of them.
    #[test]
    fn a_cleanup_pass_sweeps_the_deliveries_the_store_queued() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let local = AccountId::from_bytes([7; 32]);
        let folders = StickerPackFolders::of(&app);
        let bytes = sticker(50);
        let delivery = DeliveryId::from_bytes([4; DeliveryId::BYTE_LEN]);
        let id = super::store_received_sticker(&app, &bytes, delivery).unwrap();
        assert_eq!(
            super::sweep_received_stickers(
                &app,
                local,
                super::ReceivedStickerSweep::Deliveries(&[delivery]),
            )
            .unwrap(),
            1,
            "a message the archive no longer holds lets its sticker go"
        );
        assert_eq!(folders.sticker(&id, bytes.len()), None);
    }

    /// Review M2: a sticker a Space caches or this account sends in a DM is no longer the
    /// received messages' alone: their message expiring leaves it.
    #[test]
    fn a_space_or_sent_copy_outlives_the_received_message() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let local = AccountId::from_bytes([7; 32]);
        let folders = StickerPackFolders::of(&app);
        let bytes = sticker(60);
        let id = super::store_received_sticker(
            &app,
            &bytes,
            DeliveryId::from_bytes([5; DeliveryId::BYTE_LEN]),
        )
        .unwrap();
        crate::store_local_sticker(&app, &bytes).unwrap();
        assert_eq!(
            super::sweep_received_stickers(&app, local, super::ReceivedStickerSweep::Every)
                .unwrap(),
            0
        );
        assert_eq!(folders.sticker(&id, bytes.len()), Some(bytes));
    }
}

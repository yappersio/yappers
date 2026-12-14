use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use hub_core::{
    ids::{AccountId, IrohEndpointId},
    sticker::StickerPackId,
    sticker_pack::StickerPackItemKind,
    wire::Ed25519PublicKey,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::{IrohEndpointAddr, endpoint_addr_from_id};

use super::{
    COPIED_PACK_DIRECTORY, NetworkStickerPackPeers, ServeBudget, StickerPackFolders,
    StickerPackPeerDialer,
};
use crate::{
    PublishedSticker, StickerPackError, StickerPackPeers, copy_sticker_pack,
    sign_sticker_pack_manifest, sticker_pack_ref,
};

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

const AUTHOR: AccountId = AccountId::from_bytes([3; 32]);

fn sticker(side: u32, shade: u8) -> Vec<u8> {
    let mut image = image::RgbaImage::new(side, side);
    for pixel in image.pixels_mut() {
        *pixel = image::Rgba([shade, 0x40, 0x80, 0xff]);
    }
    let mut png = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut png),
        image.as_raw(),
        side,
        side,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    crate::import_sticker(&png, "").unwrap().bytes
}

fn hex(bytes: &[u8; 32]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

struct Published {
    device: DeviceKeyBundle,
    stickers: Vec<Vec<u8>>,
    manifest: Vec<u8>,
    reference: hub_core::sticker::StickerPackRef,
}

fn publish(folders: &StickerPackFolders, pack: u8) -> Published {
    let device = DeviceKeyBundle::generate(1, &mut Entropy(1)).unwrap();
    let stickers = vec![sticker(24, pack), sticker(32, pack.wrapping_add(1))];
    for bytes in &stickers {
        folders.write_sticker(bytes).unwrap();
    }
    let listed: Vec<_> = stickers
        .iter()
        .map(|bytes| PublishedSticker {
            bytes,
            title: "Dot",
            keywords: "",
        })
        .collect();
    let (signed, manifest, hash) = sign_sticker_pack_manifest(
        &device,
        AUTHOR,
        StickerPackId([pack; 16]),
        1,
        "Dots",
        &listed,
    )
    .unwrap();
    folders
        .write_published_manifest(&[pack; 16], &manifest)
        .unwrap();
    Published {
        reference: sticker_pack_ref(&signed, hash),
        device,
        stickers,
        manifest,
    }
}

/// Folders under `root`, sealed with a fresh data folder key.
fn folders_in(root: &std::path::Path) -> StickerPackFolders {
    let key = hub_crypto::DataAtRestKey::generate(&mut Entropy(42)).unwrap();
    StickerPackFolders::with_key(root, &key)
}

/// At rest, every sticker and manifest is sealed: no file holds a WebP
/// header or the manifest's plaintext, and the pack still serves and copies.
#[tokio::test]
async fn stickers_and_manifests_are_sealed_at_rest_and_still_serve() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let pack = publish(&folders, 9);
    folders.keep_copied_manifest(&pack.manifest).unwrap();
    let mut files = Vec::new();
    for folder in [
        folders.stickers.clone(),
        folders.manifests.clone(),
        folders.manifests.join(COPIED_PACK_DIRECTORY),
    ] {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.path().is_file() {
                files.push(std::fs::read(entry.path()).unwrap());
            }
        }
    }
    assert_eq!(files.len(), 4);
    let title = b"Dots";
    for raw in &files {
        assert!(
            !raw.windows(4)
                .any(|window| window == b"RIFF" || window == b"WEBP")
        );
        assert!(!raw.windows(title.len()).any(|window| window == title));
        assert!(
            !raw.windows(32)
                .any(|window| window == pack.manifest.get(..32).unwrap())
        );
    }
    // Opened in memory and re-hashed, the pack still serves and copies.
    assert_eq!(
        folders.public_item(StickerPackItemKind::MANIFEST, &pack.reference.manifest),
        Some(pack.manifest.clone())
    );
    let holder = address(15);
    let mut held = HashMap::new();
    held.insert(
        pack.reference.manifest,
        folders
            .public_item(StickerPackItemKind::MANIFEST, &pack.reference.manifest)
            .unwrap(),
    );
    for bytes in &pack.stickers {
        held.insert(
            id(bytes),
            folders
                .public_item(StickerPackItemKind::STICKER, &id(bytes))
                .unwrap(),
        );
    }
    let peers = NetworkStickerPackPeers::new(
        FakePeers {
            holdings: HashMap::from([(holder.clone(), held)]),
            asked: AtomicUsize::new(0),
        },
        vec![holder],
    );
    let device = &pack.device;
    let key = |account: AccountId, device_id, generation| -> Option<Ed25519PublicKey> {
        (account == AUTHOR && device_id == device.device_id() && generation == device.generation())
            .then(|| device.signing_key().public_key())
    };
    let copied = copy_sticker_pack(&peers, &pack.reference, key, |_, _| {}, || false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(copied.stickers.len(), 2);
}

fn id(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// Isolation: the serve index answers only items of public packs. A private
/// sticker in the same folder, any other file, and an encrypted DM or Space
/// attachment (which lives elsewhere and is named by its ciphertext hash)
/// are all "none".
/// The sticker folder is shared by every kind of sticker: a second store of
/// the same bytes reports that it wrote nothing, so a caller that cleans up
/// after itself never removes a file another sticker already held.
#[test]
fn storing_a_held_sticker_again_reports_no_new_file() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let bytes = sticker(24, 7);
    let (first_id, first_created) = folders.write_sticker_reporting(&bytes).unwrap();
    let (second_id, second_created) = folders.write_sticker_reporting(&bytes).unwrap();
    assert_eq!(first_id, second_id);
    assert!(first_created);
    assert!(!second_created);
    assert_eq!(folders.write_sticker(&bytes).unwrap(), first_id);
}

/// Round-1/2 review: the sticker folder is shared, so a personal delete or a
/// forward's cleanup never removes a file a received message still needs; the
/// file goes with that message's mark (one per delivery). Marks live beside the
/// folder, which still holds only stickers.
#[test]
fn a_sticker_a_received_message_needs_is_never_removed() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let received = sticker(24, 11);
    let personal = sticker(24, 12);
    let first = [1_u8; 16];
    let second = [2_u8; 16];
    let received_id = folders.write_received_sticker(&received, &first).unwrap();
    assert_eq!(
        folders.write_received_sticker(&received, &second).unwrap(),
        received_id
    );
    let personal_id = folders.write_sticker(&personal).unwrap();
    assert!(!folders.remove_sticker(&received_id).unwrap());
    assert_eq!(
        folders.sticker(&received_id, received.len()),
        Some(received.clone())
    );
    assert!(folders.remove_sticker(&personal_id).unwrap());
    assert_eq!(folders.sticker(&personal_id, personal.len()), None);
    // One of its two messages goes: the file stays for the other.
    assert_eq!(
        folders
            .sweep_received(|delivery| delivery == second)
            .unwrap(),
        0
    );
    assert!(folders.kept_for_received(&received_id));
    assert_eq!(folders.sweep_received(|_| false).unwrap(), 1);
    assert_eq!(folders.sticker(&received_id, received.len()), None);
    assert!(std::fs::read_dir(&folders.stickers).unwrap().all(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".webp")
    }));
}

/// Review M2: a personal delete hands a file back to the received messages only when it was
/// theirs alone before the person stored it; one a pack also holds stays when they go.
#[test]
fn a_personal_delete_hands_back_only_what_was_received_alone() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let received = sticker(24, 21);
    let packed = sticker(24, 22);
    let delivery = [1_u8; 16];
    let received_id = folders
        .write_received_sticker(&received, &delivery)
        .unwrap();
    let packed_id = folders.write_received_sticker(&packed, &delivery).unwrap();
    // A pack holds the second file too, then the person stores both as their own.
    folders.hold_stickers(&[packed_id], || Ok(())).unwrap();
    folders.store_personal_sticker(&received).unwrap();
    folders.store_personal_sticker(&packed).unwrap();
    assert!(!folders.remove_sticker(&received_id).unwrap());
    assert!(!folders.remove_sticker(&packed_id).unwrap());

    assert_eq!(folders.sweep_received(|_| false).unwrap(), 1);
    assert_eq!(folders.sticker(&received_id, received.len()), None);
    assert_eq!(
        folders.sticker(&packed_id, packed.len()),
        Some(packed),
        "the pack's file stays"
    );
}

/// Review M2: a personal save and a sweep of the received messages that kept the same file
/// never interleave: whichever runs first, the person's sticker is there afterwards.
#[test]
fn a_personal_save_racing_a_sweep_keeps_the_sticker() {
    let root = tempfile::tempdir().unwrap();
    let folders = Arc::new(folders_in(root.path()));
    for round in 0..24_u8 {
        let bytes = Arc::new(sticker(24, round.wrapping_mul(9)));
        let id = folders
            .write_received_sticker(&bytes, &[round; 16])
            .unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let saver = {
            let (folders, bytes, barrier) = (folders.clone(), bytes.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                folders.store_personal_sticker(&bytes).unwrap();
            })
        };
        barrier.wait();
        // The message expired: nothing needs the file but the personal save.
        folders.sweep_received(|_| false).unwrap();
        saver.join().unwrap();
        assert_eq!(
            folders.sticker(&id, bytes.len()).as_deref(),
            Some(bytes.as_slice()),
            "round {round}: the saved sticker is kept"
        );
        assert!(folders.remove_sticker(&id).unwrap());
    }
}

/// Coordinator follow-up 1: a personal delete keeps a file a Space sticker still shows; only
/// the personal entry goes.
#[test]
fn a_personal_delete_keeps_a_file_a_space_sticker_shows() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let bytes = sticker(24, 31);
    let id = folders.write_space_sticker(&bytes).unwrap();
    folders.store_personal_sticker(&bytes).unwrap();
    assert!(!folders.remove_sticker(&id).unwrap());
    assert_eq!(folders.sticker(&id, bytes.len()), Some(bytes));
}

/// Coordinator follow-up 2: the add-sticker preview of a sticker only received messages hold
/// does not make it the person's own. A cancel (delete when the preview wrote the file or it
/// was pending) hands it back, so it goes when its message does; a confirmed save keeps it.
#[test]
fn a_cancelled_preview_leaves_a_received_sticker_to_its_message() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let cancelled = sticker(24, 41);
    let saved = sticker(24, 42);
    let cancelled_id = folders
        .write_received_sticker(&cancelled, &[1; 16])
        .unwrap();
    let saved_id = folders.write_received_sticker(&saved, &[2; 16]).unwrap();

    let (id, created, pending) = folders.preview_personal_sticker(&cancelled).unwrap();
    assert_eq!((id, created), (cancelled_id, false));
    // The dialog's cancel: delete what the preview wrote or took from the messages.
    if created || pending {
        assert!(
            !folders.remove_sticker(&id).unwrap(),
            "its message still needs it"
        );
    }
    let (id, _, pending) = folders.preview_personal_sticker(&saved).unwrap();
    assert!(pending);
    // The dialog's save: stored as the person's own.
    folders.store_personal_sticker(&saved).unwrap();
    assert_eq!(id, saved_id);

    // Both messages expire.
    assert_eq!(folders.sweep_received(|_| false).unwrap(), 1);
    assert_eq!(folders.sticker(&cancelled_id, cancelled.len()), None);
    assert_eq!(folders.sticker(&saved_id, saved.len()), Some(saved));
}

#[test]
fn only_public_pack_items_are_served() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let pack = publish(&folders, 5);
    let private = sticker(40, 99);
    folders.write_sticker(&private).unwrap();
    let ciphertext = b"an encrypted attachment blob".to_vec();
    std::fs::write(root.path().join("blob.bin"), &ciphertext).unwrap();

    assert_eq!(
        folders.public_item(StickerPackItemKind::MANIFEST, &pack.reference.manifest),
        Some(pack.manifest.clone())
    );
    assert_eq!(
        folders.public_item(StickerPackItemKind::STICKER, &id(&pack.stickers[0])),
        Some(pack.stickers[0].clone())
    );
    assert_eq!(
        folders.public_item(StickerPackItemKind::STICKER, &id(&private)),
        None
    );
    assert_eq!(
        folders.public_item(StickerPackItemKind::STICKER, &id(&ciphertext)),
        None
    );
    assert_eq!(
        folders.public_item(StickerPackItemKind::MANIFEST, &id(&private)),
        None
    );
    // A sticker id asked as a manifest, or a manifest hash asked as a sticker.
    assert_eq!(
        folders.public_item(StickerPackItemKind::MANIFEST, &id(&pack.stickers[0])),
        None
    );
    assert_eq!(
        folders.public_item(StickerPackItemKind::STICKER, &pack.reference.manifest),
        None
    );
    // An unknown kind serves nothing.
    assert_eq!(
        folders.public_item(StickerPackItemKind(9), &pack.reference.manifest),
        None
    );
    // A sticker file whose bytes were replaced is not served under its name.
    let tampered = folders
        .stickers
        .join(format!("{}.webp", hex(&id(&pack.stickers[1]))));
    std::fs::write(&tampered, b"other bytes").unwrap();
    assert_eq!(
        folders.public_item(StickerPackItemKind::STICKER, &id(&pack.stickers[1])),
        None
    );
}

/// M20: a request for an item this device does not serve opens no manifest once the index is
/// read; the index is read again only after a writer changed the manifests.
#[test]
fn a_miss_opens_no_manifest_until_the_manifests_change() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let packs: Vec<_> = (11..14).map(|pack| publish(&folders, pack)).collect();
    let opens = || super::MANIFEST_OPENS.with(std::cell::Cell::get);
    let missing = [0xee; 32];
    let before = opens();
    for _ in 0..10 {
        assert!(
            folders
                .public_item(StickerPackItemKind::STICKER, &missing)
                .is_none()
        );
        assert!(
            folders
                .public_item(StickerPackItemKind::MANIFEST, &missing)
                .is_none()
        );
    }
    assert_eq!(opens() - before, 3, "the three manifests are opened once");

    // A hit still serves; a change of the manifests is seen at once.
    assert!(
        folders
            .public_item(StickerPackItemKind::STICKER, &id(&packs[0].stickers[0]))
            .is_some()
    );
    folders.remove_published_manifest(&[11; 16]).unwrap();
    assert!(
        folders
            .public_item(StickerPackItemKind::STICKER, &id(&packs[0].stickers[0]))
            .is_none()
    );
    assert!(
        folders
            .public_item(StickerPackItemKind::MANIFEST, &packs[1].reference.manifest)
            .is_some()
    );
}

/// Pin and unpin: publishing serves a pack, unpublishing stops it; a copied
/// pack is served while kept and not after it is forgotten.
#[test]
fn publishing_copying_and_forgetting_pin_and_unpin_a_pack() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let pack = publish(&folders, 6);
    let sticker_id = id(&pack.stickers[0]);
    assert!(
        folders
            .public_item(StickerPackItemKind::STICKER, &sticker_id)
            .is_some()
    );
    folders.remove_published_manifest(&[6; 16]).unwrap();
    assert!(
        folders
            .public_item(StickerPackItemKind::STICKER, &sticker_id)
            .is_none()
    );
    assert!(
        folders
            .public_item(StickerPackItemKind::MANIFEST, &pack.reference.manifest)
            .is_none()
    );

    folders.keep_copied_manifest(&pack.manifest).unwrap();
    assert!(folders.manifests.join(COPIED_PACK_DIRECTORY).exists());
    assert!(
        folders
            .public_item(StickerPackItemKind::STICKER, &sticker_id)
            .is_some()
    );
    folders
        .forget_copied_manifest(&pack.reference.manifest)
        .unwrap();
    assert!(
        folders
            .public_item(StickerPackItemKind::STICKER, &sticker_id)
            .is_none()
    );
}

#[test]
fn the_serve_budget_bounds_requests_and_bytes_per_peer() {
    let mut budget = ServeBudget::default();
    let now = std::time::Instant::now();
    let peer = IrohEndpointId::from_bytes([1; 32]);
    let other = IrohEndpointId::from_bytes([2; 32]);
    for _ in 0..super::PEER_REQUESTS_PER_MINUTE {
        assert!(budget.admit_request(peer, now));
    }
    assert!(!budget.admit_request(peer, now));
    assert!(budget.admit_request(other, now));
    assert!(budget.admit_bytes(other, super::PEER_BYTES_PER_MINUTE, now));
    assert!(!budget.admit_bytes(other, 1, now));
    // The next minute starts afresh.
    let later = now + super::BUDGET_WINDOW;
    assert!(budget.admit_request(peer, later));
}

/// Peers that each hold a fixed set of items; some are unreachable.
struct FakePeers {
    holdings: HashMap<IrohEndpointAddr, HashMap<[u8; 32], Vec<u8>>>,
    asked: AtomicUsize,
}

impl StickerPackPeerDialer for FakePeers {
    async fn ask(
        &self,
        peer: &IrohEndpointAddr,
        _kind: StickerPackItemKind,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> Option<Vec<u8>> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let bytes = self.holdings.get(peer)?.get(&hash)?.clone();
        (bytes.len() <= max_bytes && id(&bytes) == hash).then_some(bytes)
    }
}

#[tokio::test]
async fn a_missing_sticker_is_retried_once_then_fails() {
    let peers = NetworkStickerPackPeers::new(
        FakePeers {
            holdings: HashMap::new(),
            asked: AtomicUsize::new(0),
        },
        vec![address(12)],
    );
    assert_eq!(
        peers.sticker([4; 32], 100).await.err(),
        Some(StickerPackError::OwnerOffline)
    );
    assert_eq!(peers.dialer.asked.load(Ordering::Relaxed), 2);
}

fn address(seed: u8) -> IrohEndpointAddr {
    // A valid Ed25519 point: the public key of a generated device.
    let device = DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap();
    endpoint_addr_from_id(IrohEndpointId::from_bytes(
        *device.signing_key().public_key().as_bytes(),
    ))
    .unwrap()
}

#[tokio::test]
async fn an_offline_author_is_skipped_and_the_pack_comes_from_another_holder() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let pack = publish(&folders, 7);
    let author = address(10);
    let holder = address(11);
    let mut held = HashMap::new();
    held.insert(pack.reference.manifest, pack.manifest.clone());
    for bytes in &pack.stickers {
        held.insert(id(bytes), bytes.clone());
    }
    // The author holds nothing reachable; the other holder has the pack.
    let peers = NetworkStickerPackPeers::new(
        FakePeers {
            holdings: HashMap::from([(author.clone(), HashMap::new()), (holder.clone(), held)]),
            asked: AtomicUsize::new(0),
        },
        vec![author, holder],
    );
    let device = &pack.device;
    let key = |account: AccountId, device_id, generation| -> Option<Ed25519PublicKey> {
        (account == AUTHOR && device_id == device.device_id() && generation == device.generation())
            .then(|| device.signing_key().public_key())
    };
    let copied = copy_sticker_pack(&peers, &pack.reference, key, |_, _| {}, || false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(copied.stickers.len(), 2);
    // Manifest: author then holder; each sticker: the holder first (it answered last).
    assert_eq!(peers.dialer.asked.load(Ordering::Relaxed), 4);

    let nobody = NetworkStickerPackPeers::new(
        FakePeers {
            holdings: HashMap::new(),
            asked: AtomicUsize::new(0),
        },
        vec![address(12)],
    );
    assert_eq!(
        copy_sticker_pack(
            &nobody,
            &pack.reference,
            |_, _, _| None,
            |_, _| {},
            || false
        )
        .await
        .err(),
        Some(StickerPackError::OwnerOffline)
    );
}

/// A peer that holds the manifest and answers it at once, but never finishes
/// sending a sticker: it cancels the copy while that request is in flight.
struct StallingPeer {
    manifest: ([u8; 32], Vec<u8>),
    cancel: crate::StickerPackCancel,
}

impl StickerPackPeerDialer for StallingPeer {
    async fn ask(
        &self,
        _peer: &IrohEndpointAddr,
        kind: StickerPackItemKind,
        hash: [u8; 32],
        _max_bytes: usize,
    ) -> Option<Vec<u8>> {
        if kind == StickerPackItemKind::MANIFEST && hash == self.manifest.0 {
            return Some(self.manifest.1.clone());
        }
        self.cancel.cancel();
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_cancel_stops_the_request_in_flight_and_between_stickers() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders_in(root.path());
    let pack = publish(&folders, 8);
    let device = &pack.device;
    let key = |account: AccountId, device_id, generation| -> Option<Ed25519PublicKey> {
        (account == AUTHOR && device_id == device.device_id() && generation == device.generation())
            .then(|| device.signing_key().public_key())
    };
    // In flight: the stalled sticker request ends as cancelled, not after its timeout.
    let cancel = crate::StickerPackCancel::new();
    let stalling = NetworkStickerPackPeers::new(
        StallingPeer {
            manifest: (pack.reference.manifest, pack.manifest.clone()),
            cancel: cancel.clone(),
        },
        vec![address(13)],
    )
    .with_cancel(cancel.clone());
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        copy_sticker_pack(
            &stalling,
            &pack.reference,
            key,
            |_, _| {},
            || cancel.is_cancelled(),
        ),
    )
    .await
    .expect("the cancel ended the request at once");
    assert_eq!(result.err(), Some(StickerPackError::Cancelled));

    // Between stickers: progress reports one, then the cancel stops the rest.
    let mut held = HashMap::new();
    held.insert(pack.reference.manifest, pack.manifest.clone());
    for bytes in &pack.stickers {
        held.insert(id(bytes), bytes.clone());
    }
    let holder = address(14);
    let peers = NetworkStickerPackPeers::new(
        FakePeers {
            holdings: HashMap::from([(holder.clone(), held)]),
            asked: AtomicUsize::new(0),
        },
        vec![holder],
    );
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut seen = Vec::new();
    let copied = copy_sticker_pack(
        &peers,
        &pack.reference,
        key,
        |done, total| {
            seen.push((done, total));
            stop.store(true, Ordering::Relaxed);
        },
        || stop.load(Ordering::Relaxed),
    )
    .await
    .unwrap();
    assert!(copied.is_none());
    assert_eq!(seen, vec![(1, 2)]);
}

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use hub_core::{ids::AccountId, sticker::StickerPackId, wire::Ed25519PublicKey};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

use super::{
    PublishedSticker, StickerPackError, StickerPackPeers, copy_sticker_pack,
    sign_sticker_pack_manifest, sticker_pack_ref, verify_sticker_pack_manifest,
};

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}

const AUTHOR: AccountId = AccountId::from_bytes([3; 32]);

/// A still sticker of `side` pixels in colour `shade`, as the import writes it.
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

/// A peer that holds a fixed set of blobs by hash, and counts sticker reads.
struct FakePeer {
    blobs: HashMap<[u8; 32], Vec<u8>>,
    reachable: bool,
    reads: AtomicUsize,
}

impl StickerPackPeers for FakePeer {
    async fn manifest(
        &self,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> Result<Vec<u8>, StickerPackError> {
        self.get(hash, max_bytes)
    }
    async fn sticker(&self, id: [u8; 32], max_bytes: usize) -> Result<Vec<u8>, StickerPackError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.get(id, max_bytes)
    }
}

impl FakePeer {
    fn get(&self, hash: [u8; 32], max_bytes: usize) -> Result<Vec<u8>, StickerPackError> {
        if !self.reachable {
            return Err(StickerPackError::OwnerOffline);
        }
        let bytes = self
            .blobs
            .get(&hash)
            .ok_or(StickerPackError::OwnerOffline)?;
        if bytes.len() > max_bytes {
            return Err(StickerPackError::StickerMismatch);
        }
        Ok(bytes.clone())
    }
}

struct Published {
    author: DeviceKeyBundle,
    stickers: Vec<Vec<u8>>,
    bytes: Vec<u8>,
    reference: hub_core::sticker::StickerPackRef,
}

fn published() -> Published {
    let author = device(1);
    let stickers = vec![sticker(32, 10), sticker(48, 20), sticker(64, 30)];
    let listed: Vec<_> = stickers
        .iter()
        .map(|bytes| PublishedSticker {
            bytes,
            title: "Dot",
            keywords: "🙂",
        })
        .collect();
    let (manifest, bytes, hash) =
        sign_sticker_pack_manifest(&author, AUTHOR, StickerPackId([4; 16]), 7, "Dots", &listed)
            .unwrap();
    assert_eq!(manifest.unsigned.stickers.as_slice()[1].width, 48);
    Published {
        reference: sticker_pack_ref(&manifest, hash),
        author,
        stickers,
        bytes,
    }
}

fn key_of(
    device: &DeviceKeyBundle,
) -> impl Fn(AccountId, hub_core::ids::DeviceId, u32) -> Option<Ed25519PublicKey> + '_ {
    move |account, device_id, generation| {
        (account == AUTHOR && device_id == device.device_id() && generation == device.generation())
            .then(|| device.signing_key().public_key())
    }
}

#[test]
fn a_manifest_verifies_against_its_reference_and_its_author_device() {
    let pack = published();
    let manifest =
        verify_sticker_pack_manifest(&pack.bytes, &pack.reference, key_of(&pack.author)).unwrap();
    assert_eq!(manifest.unsigned.title.as_str(), "Dots");
}

#[test]
fn a_tampered_manifest_a_foreign_reference_or_a_wrong_signer_is_refused() {
    let pack = published();
    let mut tampered = pack.bytes.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert_eq!(
        verify_sticker_pack_manifest(&tampered, &pack.reference, key_of(&pack.author)).unwrap_err(),
        StickerPackError::HashMismatch
    );
    // The same manifest named under another author or pack.
    let mut foreign = pack.reference;
    foreign.author = AccountId::from_bytes([9; 32]);
    assert_eq!(
        verify_sticker_pack_manifest(&pack.bytes, &foreign, key_of(&pack.author)).unwrap_err(),
        StickerPackError::HashMismatch
    );
    // A device the author's manifest does not list, or another device's key.
    assert_eq!(
        verify_sticker_pack_manifest(&pack.bytes, &pack.reference, |_, _, _| None).unwrap_err(),
        StickerPackError::UnknownSigner
    );
    let other = device(2);
    assert_eq!(
        verify_sticker_pack_manifest(&pack.bytes, &pack.reference, |_, _, _| {
            Some(other.signing_key().public_key())
        })
        .unwrap_err(),
        StickerPackError::BadSignature
    );
}

fn peer(pack: &Published, reachable: bool) -> FakePeer {
    let mut blobs = HashMap::new();
    blobs.insert(pack.reference.manifest, pack.bytes.clone());
    for bytes in &pack.stickers {
        blobs.insert(*blake3::hash(bytes).as_bytes(), bytes.clone());
    }
    FakePeer {
        blobs,
        reachable,
        reads: AtomicUsize::new(0),
    }
}

#[tokio::test]
async fn a_copy_checks_every_sticker_and_preserves_its_exact_bytes() {
    let pack = published();
    let source = peer(&pack, true);
    let mut steps = Vec::new();
    let copied = copy_sticker_pack(
        &source,
        &pack.reference,
        key_of(&pack.author),
        |done, total| steps.push((done, total)),
        || false,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(copied.stickers.len(), 3);
    for (sticker, original) in copied.stickers.iter().zip(&pack.stickers) {
        assert_eq!(&sticker.bytes, original);
        assert_eq!(sticker.sticker_id, *blake3::hash(original).as_bytes());
    }
    assert_eq!(source.reads.load(Ordering::Relaxed), 3);
    assert_eq!(steps, vec![(1, 3), (2, 3), (3, 3)]);
    assert_eq!(copied.manifest_bytes, pack.bytes);
}

#[tokio::test]
async fn a_peer_serving_other_bytes_an_unreachable_owner_or_a_cancel_copies_nothing() {
    let pack = published();
    let mut lying = peer(&pack, true);
    let second = *blake3::hash(&pack.stickers[1]).as_bytes();
    lying.blobs.insert(second, pack.stickers[2].clone());
    assert_eq!(
        copy_sticker_pack(
            &lying,
            &pack.reference,
            key_of(&pack.author),
            |_, _| {},
            || false
        )
        .await
        .err(),
        Some(StickerPackError::StickerMismatch)
    );
    let offline = peer(&pack, false);
    assert_eq!(
        copy_sticker_pack(
            &offline,
            &pack.reference,
            key_of(&pack.author),
            |_, _| {},
            || false
        )
        .await
        .err(),
        Some(StickerPackError::OwnerOffline)
    );
    let source = peer(&pack, true);
    assert!(
        copy_sticker_pack(
            &source,
            &pack.reference,
            key_of(&pack.author),
            |_, _| {},
            || true
        )
        .await
        .unwrap()
        .is_none()
    );
}

/// A fresh account with its own device, as the product creates one.
fn account() -> (std::sync::Arc<crate::HubApp>, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
    app.create_account(crate::InitialVaultProtector::Password(
        &hub_crypto::VaultPassword::new("sticker-pack-test"),
    ))
    .unwrap();
    (app, directory)
}

/// Rank 62: a friend's pack manifest verifies against the friend's device from the peer
/// governance this account holds for it (its own governance store holds only this account's),
/// with no Space shared; a device the friend's manifest does not list stays unknown.
#[test]
fn a_friends_signing_device_is_found_in_its_peer_governance() {
    let (owner, _owner_dir) = account();
    let (member, _member_dir) = account();
    let owner_account = owner
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let entry = owner
        .current_manifest_authority(owner_account)
        .unwrap()
        .manifest()
        .id_body
        .active_devices
        .as_slice()[0]
        .clone();
    assert_eq!(
        member.sticker_pack_signer_key(
            owner_account,
            entry.device_id,
            entry.device_generation,
            None
        ),
        None,
        "a stranger's device is unknown"
    );
    let authority = owner.current_manifest_authority(owner_account).unwrap();
    crate::friend_test_support::install_peer_authority(
        &member,
        owner_account,
        authority.operations(),
    );
    assert_eq!(
        member.sticker_pack_signer_key(
            owner_account,
            entry.device_id,
            entry.device_generation,
            None
        ),
        Some(entry.signing_public_key)
    );
    assert_eq!(
        member.sticker_pack_signer_key(
            owner_account,
            entry.device_id,
            entry.device_generation + 1,
            None
        ),
        None
    );
}

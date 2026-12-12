//! Public sticker packs: signing a manifest for one of this account's packs,
//! verifying a received one, and copying a pack from the peers that hold it.
//!
//! A manifest ([`hub_core::sticker_pack::StickerPackManifest`]) is accepted
//! only when all of these hold:
//! - its bytes hash to the manifest hash the sticker's
//!   [`StickerPackRef`] names, and it names that author and pack;
//! - it decodes canonically within its bounds (a newer manifest kind this
//!   build does not know is [`StickerPackError::NewerVersion`], never a crash);
//! - its signer is an active device of the author account, in the device
//!   manifest this app already holds for that account
//!   ([`HubApp::sticker_pack_signer_key`]), and the signature verifies.
//!
//! Every sticker is then fetched by its BLAKE3 id, held to the length the
//! manifest declares, re-hashed, and checked by [`validate_sticker_bytes`]
//! (the received-sticker check) before it is kept.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, RoomId},
    sticker::{StickerPackId, StickerPackRef, StickerTitle},
    sticker_pack::{
        STICKER_PACK_MANIFEST_BYTES, StickerPackEntry, StickerPackManifest,
        StickerPackManifestUnsigned,
    },
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, verify_sticker_pack_manifest_signature};

use crate::{HubApp, validate_sticker_bytes};

/// Why a pack could not be published, verified or copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StickerPackError {
    #[error("the pack's manifest or one of its stickers is malformed")]
    Malformed,
    #[error("the manifest is a newer kind this build does not know")]
    NewerVersion,
    #[error("the manifest is not the one the sticker names")]
    HashMismatch,
    #[error("the manifest's signer is not a device of the pack's author")]
    UnknownSigner,
    #[error("the manifest's signature does not verify")]
    BadSignature,
    #[error("a sticker's bytes are not the ones the manifest names")]
    StickerMismatch,
    #[error("no peer that holds the pack can be reached now")]
    OwnerOffline,
    #[error("the copy was cancelled")]
    Cancelled,
}

/// One sticker a pack is published with: its canonical bytes, title and emoji.
pub struct PublishedSticker<'a> {
    pub bytes: &'a [u8],
    pub title: &'a str,
    pub keywords: &'a str,
}

/// Signs the manifest of this account's pack `pack_id` as `device`: each
/// sticker's dimensions come from its own bytes, never a claim. Answers the
/// manifest, its canonical bytes and its hash.
pub fn sign_sticker_pack_manifest(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    pack_id: StickerPackId,
    revision: u64,
    title: &str,
    stickers: &[PublishedSticker<'_>],
) -> Result<(StickerPackManifest, Vec<u8>, [u8; 32]), StickerPackError> {
    let mut entries = Vec::with_capacity(stickers.len());
    for sticker in stickers {
        let (width, height) =
            validate_sticker_bytes(sticker.bytes).map_err(|_| StickerPackError::StickerMismatch)?;
        entries.push(StickerPackEntry {
            sticker_id: *blake3::hash(sticker.bytes).as_bytes(),
            title: StickerTitle::sanitized(sticker.title),
            keywords: bounded_text(sticker.keywords),
            width,
            height,
            bytes: u32::try_from(sticker.bytes.len()).map_err(|_| StickerPackError::Malformed)?,
        });
    }
    let cover = entries.first().map(|entry| entry.sticker_id);
    let unsigned = StickerPackManifestUnsigned {
        version: WireVersion::new(),
        author_account_id: account_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        pack_id,
        revision,
        title: bounded_text(title),
        cover,
        stickers: hub_core::bounded::BoundedVec::new(entries)
            .map_err(|_| StickerPackError::Malformed)?,
        ext: Default::default(),
    };
    let manifest = device
        .sign_sticker_pack_manifest(unsigned)
        .map_err(|_| StickerPackError::Malformed)?;
    let bytes = encode_canonical_body(&manifest).map_err(|_| StickerPackError::Malformed)?;
    let hash = *blake3::hash(&bytes).as_bytes();
    Ok((manifest, bytes, hash))
}

/// `text` without control characters, cut to whole characters within `N` bytes.
fn bounded_text<const N: usize>(text: &str) -> hub_core::bounded::BoundedString<N> {
    let mut kept = String::new();
    for character in text.chars().filter(|character| !character.is_control()) {
        if kept.len() + character.len_utf8() > N {
            break;
        }
        kept.push(character);
    }
    hub_core::bounded::BoundedString::new(kept).expect("cut to the bound")
}

/// The pack reference a sticker of this signed manifest carries.
#[must_use]
pub fn sticker_pack_ref(manifest: &StickerPackManifest, manifest_hash: [u8; 32]) -> StickerPackRef {
    StickerPackRef {
        author: manifest.unsigned.author_account_id,
        pack_id: manifest.unsigned.pack_id,
        manifest: manifest_hash,
    }
}

/// Verifies received manifest `bytes` against the reference a sticker
/// carried; `signer_key` answers the signing key of an active device of an
/// account, from the governance this app holds.
pub fn verify_sticker_pack_manifest(
    bytes: &[u8],
    expected: &StickerPackRef,
    signer_key: impl FnOnce(AccountId, DeviceId, u32) -> Option<Ed25519PublicKey>,
) -> Result<StickerPackManifest, StickerPackError> {
    if bytes.is_empty() || bytes.len() > STICKER_PACK_MANIFEST_BYTES {
        return Err(StickerPackError::Malformed);
    }
    if *blake3::hash(bytes).as_bytes() != expected.manifest {
        return Err(StickerPackError::HashMismatch);
    }
    let manifest: StickerPackManifest =
        decode_canonical_body(bytes).map_err(|error| match error {
            CanonicalWireError::Unknown(_) => StickerPackError::NewerVersion,
            _ => StickerPackError::Malformed,
        })?;
    let unsigned = &manifest.unsigned;
    if unsigned.author_account_id != expected.author || unsigned.pack_id != expected.pack_id {
        return Err(StickerPackError::HashMismatch);
    }
    let key = signer_key(
        unsigned.author_account_id,
        unsigned.author_device_id,
        unsigned.author_device_generation,
    )
    .ok_or(StickerPackError::UnknownSigner)?;
    verify_sticker_pack_manifest_signature(key, &manifest)
        .map_err(|_| StickerPackError::BadSignature)?;
    Ok(manifest)
}

impl HubApp {
    /// The signing key of `account_id`'s active device `device_id` at
    /// `generation`: from this account's own governance, a friend's current
    /// peer governance, else from the Space `room_id` both are in.
    /// `None` for a device no manifest held here lists as active.
    pub fn sticker_pack_signer_key(
        self: &std::sync::Arc<Self>,
        account_id: AccountId,
        device_id: DeviceId,
        generation: u32,
        room_id: Option<RoomId>,
    ) -> Option<Ed25519PublicKey> {
        let find = |manifest: &hub_core::manifest::DeviceManifest| {
            manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
                .map(|entry| entry.signing_public_key)
        };
        // This account: its own governance.
        if let Ok(authority) = self.current_manifest_authority(account_id)
            && let Some(key) = find(authority.manifest())
        {
            return Some(key);
        }
        // A friend: the current manifest its peer governance proves here (the account's own
        // governance store holds only this account's).
        if let Some(local) = self
            .store()
            .local_identity()
            .ok()
            .flatten()
            .map(|identity| identity.account_id())
            && local != account_id
            && let Ok(manifest) =
                crate::delivery_retry::recipient_devices::current_manifest(self, local, account_id)
            && let Some(key) = find(&manifest)
        {
            return Some(key);
        }
        self.scoped_rooms()
            .member_device_signing_key(room_id?, account_id, device_id, generation)
    }
}

/// Where a pack's manifest and stickers come from: its author's devices
/// when reachable, else any peer that holds them, each by its BLAKE3 hash.
pub trait StickerPackPeers {
    /// The manifest whose bytes hash to `hash`, at most `max_bytes` long.
    fn manifest(
        &self,
        hash: [u8; 32],
        max_bytes: usize,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, StickerPackError>> + Send;
    /// The sticker whose canonical bytes hash to `sticker_id`, at most
    /// `max_bytes` long.
    fn sticker(
        &self,
        sticker_id: [u8; 32],
        max_bytes: usize,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, StickerPackError>> + Send;
}

/// A verified manifest and its complete set of checked images, in manifest order.
pub struct CopiedStickerPack {
    pub manifest: StickerPackManifest,
    pub manifest_bytes: Vec<u8>,
    pub stickers: Vec<crate::ImportedSticker>,
}

/// Copies the pack `expected` names: the manifest, verified, then every
/// sticker from the local or remote source, checked one by one. `progress` hears how
/// many stickers are done of how many; `cancelled` stops between stickers.
pub async fn copy_sticker_pack<P: StickerPackPeers>(
    peers: &P,
    expected: &StickerPackRef,
    signer_key: impl FnOnce(AccountId, DeviceId, u32) -> Option<Ed25519PublicKey>,
    mut progress: impl FnMut(usize, usize),
    cancelled: impl Fn() -> bool,
) -> Result<Option<CopiedStickerPack>, StickerPackError> {
    let manifest_bytes = peers
        .manifest(expected.manifest, STICKER_PACK_MANIFEST_BYTES)
        .await?;
    let manifest = verify_sticker_pack_manifest(&manifest_bytes, expected, signer_key)?;
    let entries = manifest.unsigned.stickers.as_slice();
    let mut stickers = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        if cancelled() {
            return Ok(None);
        }
        let bytes = peers
            .sticker(entry.sticker_id, entry.bytes as usize)
            .await?;
        if bytes.len() != entry.bytes as usize
            || *blake3::hash(&bytes).as_bytes() != entry.sticker_id
            || validate_sticker_bytes(&bytes).ok() != Some((entry.width, entry.height))
        {
            return Err(StickerPackError::StickerMismatch);
        }
        stickers.push(crate::ImportedSticker {
            bytes,
            sticker_id: entry.sticker_id,
            title: entry.title.clone(),
            width: entry.width,
            height: entry.height,
        });
        progress(index + 1, entries.len());
    }
    Ok(Some(CopiedStickerPack {
        manifest,
        manifest_bytes,
        stickers,
    }))
}

#[cfg(test)]
#[path = "sticker_pack_tests.rs"]
mod tests;

//! Restore rendezvous (P-ACCOUNT-BACKUP, "Restore locators"): a short-lived route a device
//! restoring from the recovery words publishes while its mailbox is unreachable, and the grant
//! that lets one accepted friend find it.
//!
//! The locator lives under a pkarr key derived from the recovery words, never under the public
//! account id, and its body is sealed under a key derived from the words too: a relay sees an
//! unlinkable key and ciphertext. The account's root-holding device hands each accepted friend a
//! [`RestoreRendezvousGrant`] over the friend packet lane, signed by the account root
//! ([`SignedRestoreRendezvousGrant`]): the locator's public key, its seal key, and a holder secret
//! derived from the words and that friend's account id. A friend answering a locator proves it
//! with the holder secret, so the restoring device admits one candidate per friend account and
//! none from anyone else, without knowing its friends yet.
use crate::{
    account_backup::AccountBackupVersion,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    ids::{AccountId, IrohEndpointId},
    limits::SMALL_EXTENSION_BYTES,
    manifest::{DirectAddresses, RelayUrls},
    wire::{Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

pub const RESTORE_LOCATOR_RECORD_NAME: &str = "_hub-restore";
pub const RESTORE_LOCATOR_BODY_BYTES: usize = 512 + crate::limits::SMALL_EXTENSION_BYTES;
/// A sealed locator: the 4-byte seal generation, a 24-byte nonce, the body and a 16-byte tag.
/// A parked record (no restore running) is the generation alone.
pub const RESTORE_LOCATOR_SEALED_BYTES: usize = 4 + 24 + RESTORE_LOCATOR_BODY_BYTES + 16;
/// Seal generations per grant epoch. Each unfriend or block of a granted friend moves the
/// account to the next generation; a grant of generation `g` opens locators sealed at `g` or
/// below within its own epoch and never above, so a former friend's grant cannot read a later
/// restore's locator. A seal generation is the whole `u32`: its high 16 bits name the epoch
/// ([`restore_seal_epoch`]) and its low 16 bits the step inside it. Past an epoch's last step
/// the account moves on to the next epoch's first, whose chain shares no key with the old one,
/// so revocation never stops working.
pub const RESTORE_SEAL_GENERATIONS: u32 = 1 << 16;

/// The grant epoch of a seal `generation`: its high 16 bits.
#[must_use]
pub const fn restore_seal_epoch(generation: u32) -> u32 {
    generation / RESTORE_SEAL_GENERATIONS
}

/// The step of a seal `generation` inside its epoch: its low 16 bits.
#[must_use]
pub const fn restore_seal_step(generation: u32) -> u32 {
    generation % RESTORE_SEAL_GENERATIONS
}
pub const RESTORE_LOCATOR_LIFETIME_MS: u64 = 5 * 60 * 1000;
/// The longest a locator may live: the backup search after a restore (#32) renews one about
/// hourly for its whole window, so a friend's lookup at any time finds it.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const RESTORE_LOCATOR_MAX_LIFETIME_MS: u64 = 2 * 60 * 60 * 1000;

/// Whether a locator record issued at `issued_at_ms` is past every lifetime a locator can have
/// at `now_ms`, clock skew included. The issue time is on the record itself, so this holds for
/// a record the reader cannot open.
#[must_use]
pub const fn restore_locator_is_over(issued_at_ms: u64, now_ms: u64) -> bool {
    now_ms
        > issued_at_ms
            .saturating_add(RESTORE_LOCATOR_MAX_LIFETIME_MS)
            .saturating_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
}

/// How long a restore rendezvous grant stays valid from its issue: long enough
/// that a restore works for years after the last device went silent. The owner
/// renews it while the friendship lasts; an unfriend or block revokes it at
/// once by moving the account to the next seal generation
/// ([`RESTORE_SEAL_GENERATIONS`]), whose grants the remaining friends get at the
/// owner's next grant pass.
pub const RESTORE_RENDEZVOUS_GRANT_LIFETIME_MS: u64 = 10 * 365 * 24 * 60 * 60 * 1_000;
/// How much of a grant's life must be left before the owner renews it.
pub const RESTORE_RENDEZVOUS_GRANT_RENEW_BEFORE_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
/// The domain of a holder hint's proof.
pub const RESTORE_HOLDER_PROOF_DOMAIN: &[u8] = b"hub.restore-holder-proof.v1";
/// The fixed-length bytes of a grant's newest backup anchor ([`newest_backup_bytes`]).
pub const NEWEST_BACKUP_BYTES: usize = 1 + 8 + 32;

/// RT-12: the fixed-length bytes binding a grant's newest backup anchor into a hint proof, a
/// held grant's sealing and its stored row: a presence byte, the counter and the author device;
/// all zero without one.
#[must_use]
pub fn newest_backup_bytes(newest: Option<AccountBackupVersion>) -> [u8; NEWEST_BACKUP_BYTES] {
    let mut bytes = [0; NEWEST_BACKUP_BYTES];
    if let Some(version) = newest {
        bytes[0] = 1;
        bytes[1..9].copy_from_slice(&version.counter.to_be_bytes());
        bytes[9..].copy_from_slice(version.author_device_id.as_bytes());
    }
    bytes
}
/// The friend packet content type that carries a [`SignedRestoreRendezvousGrant`].
pub const RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE: &str =
    "application/vnd.hub.restore-rendezvous-grant.v1";
/// A transport-authenticated dialing hint, never account authority. The receiver binds
/// `holder_endpoint_id` to the actual connection peer and its pending account and nonce, and
/// checks `holder_proof` under the holder secret of `holder_account_id` before admitting one
/// bounded candidate per holder account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryHolderHint {
    pub version: WireVersion,
    pub recovered_account_id: AccountId,
    /// The friend account whose grant answers the locator.
    pub holder_account_id: AccountId,
    pub restore_nonce: [u8; 32],
    /// When the grant the holder answers under expires.
    pub grant_expires_at_ms: u64,
    /// RT-2: the seal generation of the grant the holder answers under. The holder secret is
    /// derived from it, so a holder cannot claim a newer grant than it holds, and a restore
    /// sealed at a generation refuses a hint of any grant below it.
    pub grant_generation: u32,
    /// RT-12: the newest backup version of the recovered account the holder's grant names,
    /// copied from the root-signed grant; a restore refuses to install an older copy unasked.
    pub newest_backup: Option<AccountBackupVersion>,
    pub holder_endpoint_id: IrohEndpointId,
    pub expires_at_ms: u64,
    pub direct_addresses: DirectAddresses,
    pub relay_urls: RelayUrls,
    /// Keyed BLAKE3 under the holder secret over [`Self::proof_transcript`].
    pub holder_proof: [u8; 32],
    pub ext: crate::codec::OpaqueExtensions,
}
impl RecoveryHolderHint {
    pub fn validate_at(&self, now_ms: u64) -> Result<(), CanonicalShapeError> {
        CanonicalBody::validate_shape(self)?;
        if self.expires_at_ms <= now_ms
            || self.expires_at_ms - now_ms > RESTORE_LOCATOR_MAX_LIFETIME_MS
        {
            return Err(CanonicalShapeError::new(
                "expired or excessive recovery holder hint",
            ));
        }
        Ok(())
    }

    /// The bytes [`Self::holder_proof`] covers: every field but the proof, and the restoring
    /// endpoint the hint is for, each fixed-length or length-prefixed.
    #[must_use]
    pub fn proof_transcript(&self, claimant_endpoint_id: IrohEndpointId) -> Vec<u8> {
        let mut transcript = Vec::with_capacity(256);
        transcript.extend_from_slice(RESTORE_HOLDER_PROOF_DOMAIN);
        transcript.extend_from_slice(&self.version.code().to_be_bytes());
        transcript.extend_from_slice(self.recovered_account_id.as_bytes());
        transcript.extend_from_slice(self.holder_account_id.as_bytes());
        transcript.extend_from_slice(&self.restore_nonce);
        transcript.extend_from_slice(&self.grant_expires_at_ms.to_be_bytes());
        transcript.extend_from_slice(&self.grant_generation.to_be_bytes());
        transcript.extend_from_slice(&newest_backup_bytes(self.newest_backup));
        transcript.extend_from_slice(self.holder_endpoint_id.as_bytes());
        transcript.extend_from_slice(claimant_endpoint_id.as_bytes());
        transcript.extend_from_slice(&self.expires_at_ms.to_be_bytes());
        let direct = self
            .direct_addresses
            .as_slice()
            .iter()
            .map(|value| value.as_str());
        let relays = self
            .relay_urls
            .as_slice()
            .iter()
            .map(|value| value.as_str());
        for list in [direct.collect::<Vec<_>>(), relays.collect::<Vec<_>>()] {
            transcript
                .extend_from_slice(&u16::try_from(list.len()).unwrap_or(u16::MAX).to_be_bytes());
            for value in list {
                transcript.extend_from_slice(
                    &u16::try_from(value.len()).unwrap_or(u16::MAX).to_be_bytes(),
                );
                transcript.extend_from_slice(value.as_bytes());
            }
        }
        transcript.extend_from_slice(&postcard::to_allocvec(&self.ext).unwrap_or_default());
        transcript
    }
}
impl private::Sealed for RecoveryHolderHint {}
impl CanonicalBody for RecoveryHolderHint {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "account-recovery-holder-hint-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize =
        RESTORE_LOCATOR_BODY_BYTES + 72 + crate::limits::SMALL_EXTENSION_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.recovered_account_id.as_bytes() == &[0; 32]
            || self.holder_account_id.as_bytes() == &[0; 32]
            || self.holder_account_id == self.recovered_account_id
            || self.holder_endpoint_id.as_bytes() == &[0; 32]
            || self.restore_nonce == [0; 32]
            || self.grant_expires_at_ms == 0
            || self.holder_proof == [0; 32]
            || self.expires_at_ms == 0
            || self
                .direct_addresses
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
            || self
                .relay_urls
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
        {
            return Err(CanonicalShapeError::new("invalid recovery holder hint"));
        }
        Ok(())
    }
}
impl crate::codec::WireBody for RecoveryHolderHint {
    const MESSAGE_TYPE: crate::message::MessageType = crate::message::MessageType::AccountRecovery;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreLocatorBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub claimant_endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub direct_addresses: DirectAddresses,
    pub relay_urls: RelayUrls,
    pub ext: crate::codec::OpaqueExtensions,
}
impl RestoreLocatorBody {
    pub fn validate_at(&self, now_ms: u64) -> Result<(), CanonicalShapeError> {
        CanonicalBody::validate_shape(self)?;
        let skew = crate::limits::ALLOWED_CLOCK_SKEW_MS;
        if self.issued_at_ms > now_ms.saturating_add(skew)
            || now_ms > self.expires_at_ms.saturating_add(skew)
        {
            return Err(CanonicalShapeError::new(
                "expired or future restore locator",
            ));
        }
        Ok(())
    }
}
impl private::Sealed for RestoreLocatorBody {}
impl CanonicalBody for RestoreLocatorBody {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "account-restore-locator-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RESTORE_LOCATOR_BODY_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.account_id.as_bytes() == &[0; 32]
            || self.claimant_endpoint_id.as_bytes() == &[0; 32]
            || self.nonce == [0; 32]
            || self.expires_at_ms <= self.issued_at_ms
            || self.expires_at_ms - self.issued_at_ms > RESTORE_LOCATOR_MAX_LIFETIME_MS
            || self
                .direct_addresses
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
            || self
                .relay_urls
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
        {
            return Err(CanonicalShapeError::new("invalid restore locator"));
        }
        Ok(())
    }
}

/// What one accepted friend (`holder`) needs to find and answer `owner`'s restore locator. Every
/// value is derived from `owner`'s recovery words, so a device restored from them recomputes it
/// without knowing its friends; `holder_secret` is derived from `holder`'s account id as well, so
/// one friend cannot answer as another. `Debug` hides both secrets.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreRendezvousGrant {
    pub version: WireVersion,
    pub owner: AccountId,
    pub holder: AccountId,
    /// The Ed25519 public key the locator's pkarr record lives under.
    pub locator_key: [u8; 32],
    /// The XChaCha20-Poly1305 key the locator body is sealed with.
    pub seal_key: [u8; 32],
    /// The keyed-BLAKE3 key of this holder's hint proofs.
    pub holder_secret: [u8; 32],
    /// When this grant stops authorizing the holder's hints.
    pub expires_at_ms: u64,
    /// The seal generation `seal_key` belongs to: it opens locators sealed at this
    /// generation or below.
    pub generation: u32,
    /// RT-12: the newest backup version of `owner` known when the root signed this grant: a
    /// restore holds any older copy a holder serves for the person's confirmation.
    pub newest_backup: Option<AccountBackupVersion>,
    pub ext: OpaqueExtensions,
}
impl std::fmt::Debug for RestoreRendezvousGrant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RestoreRendezvousGrant")
            .field("owner", &self.owner)
            .field("holder", &self.holder)
            .field("locator_key", &self.locator_key)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}
impl private::Sealed for RestoreRendezvousGrant {}
impl CanonicalBody for RestoreRendezvousGrant {
    const BODY_NAME: &'static str = "account-restore-rendezvous-grant-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 256 + SMALL_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.owner.as_bytes() == &[0; 32]
            || self.holder.as_bytes() == &[0; 32]
            || self.owner == self.holder
            || self.locator_key == [0; 32]
            || self.seal_key == [0; 32]
            || self.holder_secret == [0; 32]
            || self.expires_at_ms == 0
        {
            return Err(CanonicalShapeError::new("invalid restore rendezvous grant"));
        }
        Ok(())
    }
}

/// A [`RestoreRendezvousGrant`] its owner's account root signed: only the words hand a friend a
/// grant, so a device key -- a stolen sibling's included -- never can. The friend verifies the
/// signature against `grant.owner` before keeping it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRestoreRendezvousGrant {
    pub version: WireVersion,
    pub grant: RestoreRendezvousGrant,
    pub root_signature: Ed25519Signature,
}
impl private::Sealed for SignedRestoreRendezvousGrant {}
impl CanonicalBody for SignedRestoreRendezvousGrant {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.grant)
    }

    const BODY_NAME: &'static str = "account-restore-rendezvous-grant-signed-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RestoreRendezvousGrant::MAX_BODY_BYTES + 128;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.root_signature.as_bytes() == &[0; 64] {
            return Err(CanonicalShapeError::new(
                "invalid signed restore rendezvous grant",
            ));
        }
        crate::codec::encode_canonical_body(&self.grant).map_err(|error| match error {
            crate::codec::CanonicalWireError::Unknown(part) => {
                CanonicalShapeError::from_unknown(part)
            }
            _ => CanonicalShapeError::new("invalid restore rendezvous grant"),
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn hint() -> RecoveryHolderHint {
        RecoveryHolderHint {
            ext: Default::default(),
            version: WireVersion::new(),
            recovered_account_id: AccountId::from_bytes([1; 32]),
            holder_account_id: AccountId::from_bytes([2; 32]),
            restore_nonce: [3; 32],
            grant_expires_at_ms: 10_000,
            grant_generation: 1,
            newest_backup: None,
            holder_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            expires_at_ms: 10_000,
            direct_addresses: DirectAddresses::new(vec![]).unwrap(),
            relay_urls: RelayUrls::new(vec![]).unwrap(),
            holder_proof: [5; 32],
        }
    }

    /// A locator that can still be live is never called over: not by the longest lifetime, nor
    /// by a reader whose clock runs ahead within the allowed skew.
    #[test]
    fn a_locator_is_over_only_past_every_lifetime() {
        let issued = 1_000_000;
        let last = issued + RESTORE_LOCATOR_MAX_LIFETIME_MS + crate::limits::ALLOWED_CLOCK_SKEW_MS;
        for now in [0, issued, last] {
            assert!(!restore_locator_is_over(issued, now));
        }
        assert!(restore_locator_is_over(issued, last + 1));
        assert!(!restore_locator_is_over(u64::MAX, u64::MAX));
    }

    #[test]
    fn a_hint_proof_covers_every_field_but_itself_and_names_the_claimant() {
        let base = hint();
        crate::region_growth::encode_canonical_body(&base).unwrap();
        let claimant = IrohEndpointId::from_bytes([6; 32]);
        let transcript = base.proof_transcript(claimant);
        let mut reproofed = base.clone();
        reproofed.holder_proof = [9; 32];
        assert_eq!(reproofed.proof_transcript(claimant), transcript);
        assert_ne!(
            base.proof_transcript(IrohEndpointId::from_bytes([7; 32])),
            transcript
        );
        let mut changed = base.clone();
        changed.holder_account_id = AccountId::from_bytes([8; 32]);
        assert_ne!(changed.proof_transcript(claimant), transcript);
        let mut changed = base.clone();
        changed.restore_nonce = [8; 32];
        assert_ne!(changed.proof_transcript(claimant), transcript);
        let mut changed = base.clone();
        changed.grant_generation += 1;
        assert_ne!(changed.proof_transcript(claimant), transcript);
        let mut changed = base.clone();
        changed.holder_endpoint_id = IrohEndpointId::from_bytes([8; 32]);
        assert_ne!(changed.proof_transcript(claimant), transcript);
        let mut changed = base;
        changed.expires_at_ms += 1;
        assert_ne!(changed.proof_transcript(claimant), transcript);

        // The wire version and extension region are covered too.
        let mut changed = hint();
        changed.ext.unknown.push(2, vec![1, 2]);
        assert_ne!(
            changed.proof_transcript(claimant),
            hint().proof_transcript(claimant)
        );
    }

    /// RT-12: a holder cannot drop or lower the newest backup version its grant names without
    /// breaking its proof.
    #[test]
    fn a_hint_proof_covers_the_newest_backup_anchor() {
        let claimant = IrohEndpointId::from_bytes([6; 32]);
        let version = |counter| AccountBackupVersion {
            counter,
            author_device_id: crate::ids::DeviceId::from_bytes([7; 32]),
        };
        let mut anchored = hint();
        anchored.newest_backup = Some(version(9));
        crate::region_growth::encode_canonical_body(&anchored).unwrap();
        let transcript = anchored.proof_transcript(claimant);
        assert_ne!(hint().proof_transcript(claimant), transcript, "dropped");
        let mut lowered = anchored.clone();
        lowered.newest_backup = Some(version(8));
        assert_ne!(lowered.proof_transcript(claimant), transcript, "lowered");
    }

    /// RT-12: the grant carries the newest backup version, under the root signature, within
    /// its body bound.
    #[test]
    fn a_grant_carries_the_newest_backup_anchor() {
        let grant = RestoreRendezvousGrant {
            version: WireVersion::new(),
            owner: AccountId::from_bytes([1; 32]),
            holder: AccountId::from_bytes([2; 32]),
            locator_key: [3; 32],
            seal_key: [4; 32],
            holder_secret: [5; 32],
            expires_at_ms: u64::MAX,
            generation: u32::MAX,
            newest_backup: Some(AccountBackupVersion {
                counter: u64::MAX,
                author_device_id: crate::ids::DeviceId::from_bytes([6; 32]),
            }),
            ext: OpaqueExtensions::default(),
        };
        let encoded = encode_canonical_body(&grant).unwrap();
        assert!(encoded.len() <= RestoreRendezvousGrant::MAX_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<RestoreRendezvousGrant>(&encoded).unwrap(),
            grant
        );
    }

    fn locator(issued_at_ms: u64, expires_at_ms: u64) -> RestoreLocatorBody {
        RestoreLocatorBody {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            claimant_endpoint_id: IrohEndpointId::from_bytes([2; 32]),
            nonce: [3; 32],
            issued_at_ms,
            expires_at_ms,
            direct_addresses: DirectAddresses::new(vec![]).unwrap(),
            relay_urls: RelayUrls::new(vec![]).unwrap(),
            ext: OpaqueExtensions::default(),
        }
    }

    /// HUNT-sync-backup-5: a friend whose clock is minutes ahead still publishes a locator
    /// this device must use now, not after its own clock catches up: the published times are
    /// signed times, and `ALLOWED_CLOCK_SKEW_MS` is the project's bound for those. A device
    /// whose clock is behind likewise keeps using a locator just past its stamped expiry.
    #[test]
    fn a_locator_issued_within_the_allowed_clock_skew_is_not_future() {
        let now = 1_000_000;
        let ahead = now + crate::limits::ALLOWED_CLOCK_SKEW_MS - 1;
        assert!(
            locator(ahead, ahead + RESTORE_LOCATOR_LIFETIME_MS)
                .validate_at(now)
                .is_ok(),
            "a friend's clock ahead by less than the allowed skew is no future locator"
        );
        assert!(
            locator(
                now + crate::limits::ALLOWED_CLOCK_SKEW_MS + 1,
                now + 600_000
            )
            .validate_at(now)
            .is_err(),
            "a locator past the allowed skew is still future"
        );
        let expires = now - 1;
        assert!(
            locator(expires - RESTORE_LOCATOR_LIFETIME_MS, expires)
                .validate_at(now)
                .is_ok(),
            "a device behind the publisher keeps the locator for the same allowance"
        );
    }

    #[test]
    fn a_grant_round_trips_and_its_debug_hides_the_secrets() {
        let grant = RestoreRendezvousGrant {
            version: WireVersion::new(),
            owner: AccountId::from_bytes([1; 32]),
            holder: AccountId::from_bytes([2; 32]),
            locator_key: [3; 32],
            seal_key: [0xa5; 32],
            holder_secret: [0x5a; 32],
            expires_at_ms: 10_000,
            generation: 0,
            newest_backup: None,
            ext: OpaqueExtensions::default(),
        };
        let encoded = encode_canonical_body(&grant).unwrap();
        assert!(encoded.len() <= RestoreRendezvousGrant::MAX_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<RestoreRendezvousGrant>(&encoded).unwrap(),
            grant
        );
        let debug = format!("{grant:?}");
        assert!(!debug.contains("seal_key") && !debug.contains("holder_secret"));
        assert!(!debug.contains("165") && !debug.contains("90"));
        let signed = SignedRestoreRendezvousGrant {
            version: WireVersion::new(),
            grant: grant.clone(),
            root_signature: Ed25519Signature::from_bytes([7; 64]),
        };
        let encoded = encode_canonical_body(&signed).unwrap();
        assert!(encoded.len() <= SignedRestoreRendezvousGrant::MAX_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<SignedRestoreRendezvousGrant>(&encoded).unwrap(),
            signed
        );
        let unsigned = SignedRestoreRendezvousGrant {
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ..signed
        };
        assert!(encode_canonical_body(&unsigned).is_err());
        let mut own = grant;
        own.holder = own.owner;
        assert!(encode_canonical_body(&own).is_err());
    }
}

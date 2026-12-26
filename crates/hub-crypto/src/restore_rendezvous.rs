//! Restore rendezvous secrets (P-ACCOUNT-BACKUP, "Restore locators"; the wire shapes are in
//! `hub_core::restore_locator`).
//!
//! Everything here comes from the recovery words through one purpose-separated HKDF, so the
//! account's root-holding device and a device restored from the same words compute the same
//! values without any network state:
//!
//! - the locator signing key: an Ed25519 key whose public half is the pkarr key the restore
//!   locator lives under. It is unrelated to the account id, so a relay that holds or serves the
//!   record learns nothing that names the account, and only a holder of the words can write it;
//! - the locator seal key: XChaCha20-Poly1305 over the locator body, so a relay never reads the
//!   restoring endpoint, its addresses or the restore nonce;
//! - the holder root: one keyed-BLAKE3 key per friend account (its holder secret), which that
//!   friend proves possession of in its hint. A friend cannot answer as another friend, and
//!   anyone without a grant cannot answer at all.
//!
//! A [`RestoreRendezvousGrant`] carries the public locator key, the seal key and one friend's
//! holder secret to that friend; it never carries the locator signing key or the holder root.
//! The account root signs it ([`crate::RootSigningKey::sign_restore_rendezvous_grant`],
//! checked by [`verify_restore_rendezvous_grant`]). The friend keeps it sealed to its own
//! device key ([`seal_rendezvous_grant`]), so a copy of the store opens nothing elsewhere.
use std::fmt;

use chacha20poly1305::{
    Tag, XChaCha20Poly1305, XNonce,
    aead::{AeadInOut, KeyInit},
};
use data_encoding::BASE64URL_NOPAD;
use hkdf::Hkdf;
use hub_core::{
    account_backup::AccountBackupVersion,
    codec::{CanonicalBody, OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, IrohEndpointId},
    restore_locator::{
        RESTORE_LOCATOR_RECORD_NAME, RESTORE_LOCATOR_SEALED_BYTES, RecoveryHolderHint,
        RestoreLocatorBody, RestoreRendezvousGrant, SignedRestoreRendezvousGrant,
    },
    wire::{Ed25519PublicKey, WireVersion},
};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{SigningSecret, unwrap_key_with_info, wrap_key_with_info},
};

const RENDEZVOUS_HKDF_SALT: &[u8] = b"hub.restore-rendezvous.v1";
const LOCATOR_SIGNING_INFO: &[u8] = b"m/hub/1/restore-locator-signing";
const LOCATOR_SEAL_INFO: &[u8] = b"m/hub/1/restore-locator-seal";
const HOLDER_ROOT_INFO: &[u8] = b"m/hub/1/restore-holder-root";
const LOCATOR_SEAL_AAD: &[u8] = b"hub.restore-locator-seal.v1";
/// The top of epoch 0's seal generation chain.
const SEAL_TOP_CONTEXT: &str = "hub.restore-locator-seal-top.v1";
/// The top of a later epoch's seal generation chain, keyed by the epoch number.
const SEAL_EPOCH_TOP_CONTEXT: &str = "hub.restore-locator-seal-epoch-top.v1";
/// One step down the seal generation chain.
const SEAL_STEP_CONTEXT: &str = "hub.restore-locator-seal-step.v1";
/// The seal generation that leads every locator record.
const GENERATION_BYTES: usize = 4;
const SEAL_NONCE_BYTES: usize = 24;
const SEAL_TAG_BYTES: usize = 16;
/// The DNS TTL of a locator record, its lifetime.
const LOCATOR_RECORD_TTL_S: u32 = 300;
/// pkarr's bound on one packet's DNS message.
const MAX_PKARR_DNS_BYTES: usize = 1_000;

/// The three derived secrets moved into or out of a device vault.
type RestoreSecretParts = (
    Zeroizing<[u8; 32]>,
    Zeroizing<[u8; 32]>,
    Zeroizing<[u8; 32]>,
);

/// The restore rendezvous secrets of one account (see the module doc). `Debug` hides them.
pub struct RestoreRendezvousSecrets {
    account: AccountId,
    locator: SigningSecret,
    seal_key: Zeroizing<[u8; 32]>,
    pub(crate) holder_root: Zeroizing<[u8; 32]>,
}

impl RestoreRendezvousSecrets {
    /// Derives the secrets from the BIP39 seed of `account`'s recovery words.
    pub(crate) fn derive(seed: &[u8], account: AccountId) -> Result<Self, CryptoError> {
        // SEC-7: `Hkdf::new` drops the extract copy; the SHA-256 cores that
        // hold the HMAC key are `ZeroizeOnDrop`.
        let hkdf = Hkdf::<Sha256>::new(Some(RENDEZVOUS_HKDF_SALT), seed);
        let expand = |info: &[u8]| {
            let mut output = Zeroizing::new([0_u8; 32]);
            hkdf.expand(info, &mut output[..])
                .map_err(|_| CryptoError::RootDerivationFailed)?;
            Ok::<_, CryptoError>(output)
        };
        Ok(Self {
            account,
            locator: SigningSecret::from_seed(expand(LOCATOR_SIGNING_INFO)?),
            seal_key: expand(LOCATOR_SEAL_INFO)?,
            holder_root: expand(HOLDER_ROOT_INFO)?,
        })
    }

    /// Rebuilds the secrets from the exact derived parts a device vault keeps
    /// (see `vault::DeviceRecoveryMaterial`). Never called with words.
    pub(crate) fn from_secret_parts(
        account: AccountId,
        locator_seed: Zeroizing<[u8; 32]>,
        seal_key: Zeroizing<[u8; 32]>,
        holder_root: Zeroizing<[u8; 32]>,
    ) -> Self {
        Self {
            account,
            locator: SigningSecret::from_seed(locator_seed),
            seal_key,
            holder_root,
        }
    }

    /// The exact derived parts, moved out for sealing into a device vault.
    pub(crate) fn into_secret_parts(self) -> RestoreSecretParts {
        (self.locator.seed_bytes(), self.seal_key, self.holder_root)
    }

    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account
    }

    /// The pkarr key the restore locator lives under.
    #[must_use]
    pub fn locator_key(&self) -> [u8; 32] {
        self.locator.public_key().into_bytes()
    }

    /// RT-2: bound to the grant's seal `generation` as well as its expiry, so a hint proves the
    /// generation of the grant it answers under, and a restore sealed above it refuses it.
    fn holder_secret(
        &self,
        holder: AccountId,
        expires_at_ms: u64,
        generation: u32,
    ) -> Zeroizing<[u8; 32]> {
        let mut input = Zeroizing::new([0_u8; 32 + 8 + 4]);
        input[..32].copy_from_slice(holder.as_bytes());
        input[32..40].copy_from_slice(&expires_at_ms.to_be_bytes());
        input[40..].copy_from_slice(&generation.to_be_bytes());
        Zeroizing::new(*blake3::keyed_hash(&self.holder_root, &input[..]).as_bytes())
    }

    /// The locator seal key of one seal generation, derived from the words-derived base key.
    /// The generations form a backward hash chain from the last one down
    /// ([`step_down_seal_key`]): a grant of generation `g` derives every key at or below `g`
    /// and none above, so moving the current friends to a new generation revokes a former
    /// friend's grant for every later restore, while a friend still on an older generation
    /// opens nothing newer than its own. No clock enters the key, so a restore years after the
    /// last device went silent seals for the same friends.
    ///
    /// Each grant epoch ([`hub_core::restore_locator::restore_seal_epoch`]) has its own chain,
    /// whose top no other epoch's key derives: once an epoch's steps run out the account moves to
    /// the next epoch, and every grant of the old one opens nothing sealed in the new one.
    fn seal_key_for(&self, generation: u32) -> Zeroizing<[u8; 32]> {
        let epoch = hub_core::restore_locator::restore_seal_epoch(generation);
        let top = if epoch == 0 {
            Zeroizing::new(blake3::derive_key(SEAL_TOP_CONTEXT, &self.seal_key[..]))
        } else {
            let mut input = Zeroizing::new([0_u8; 32 + 4]);
            input[..32].copy_from_slice(&self.seal_key[..]);
            input[32..].copy_from_slice(&epoch.to_be_bytes());
            Zeroizing::new(blake3::derive_key(SEAL_EPOCH_TOP_CONTEXT, &input[..]))
        };
        let last = hub_core::restore_locator::RESTORE_SEAL_GENERATIONS - 1;
        step_down_seal_key(
            &top,
            last - hub_core::restore_locator::restore_seal_step(generation),
        )
    }

    /// The grant that lets the friend `holder` find and answer this account's locator
    /// for [`hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_LIFETIME_MS`]
    /// from now, at seal generation 0.
    pub fn grant_for(&self, holder: AccountId) -> Result<RestoreRendezvousGrant, CryptoError> {
        self.grant_for_until(
            holder,
            hub_core::time::unix_now_ms_saturating()
                .saturating_add(hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_LIFETIME_MS),
            0,
        )
    }

    /// The grant that lets `holder` answer until `expires_at_ms` at seal
    /// `generation`; the holder secret is derived from that expiry, so an old
    /// grant cannot be presented as a renewed one.
    pub fn grant_for_until(
        &self,
        holder: AccountId,
        expires_at_ms: u64,
        generation: u32,
    ) -> Result<RestoreRendezvousGrant, CryptoError> {
        self.grants_until([holder], expires_at_ms, generation, None)
            .pop()
            .ok_or(CryptoError::InvalidProtocolBody)
    }

    /// The grants of every holder in `holders` until `expires_at_ms` at seal `generation`,
    /// each naming `newest_backup` (RT-12), deriving the generation's seal key once; a holder
    /// that cannot hold a grant (the owner itself, a zero id) is left out.
    pub fn grants_until(
        &self,
        holders: impl IntoIterator<Item = AccountId>,
        expires_at_ms: u64,
        generation: u32,
        newest_backup: Option<AccountBackupVersion>,
    ) -> Vec<RestoreRendezvousGrant> {
        if expires_at_ms == 0 {
            return Vec::new();
        }
        let seal_key = self.seal_key_for(generation);
        holders
            .into_iter()
            .filter(|holder| *holder != self.account && holder.as_bytes() != &[0; 32])
            .map(|holder| RestoreRendezvousGrant {
                version: WireVersion::new(),
                owner: self.account,
                holder,
                locator_key: self.locator_key(),
                seal_key: *seal_key,
                holder_secret: *self.holder_secret(holder, expires_at_ms, generation),
                expires_at_ms,
                generation,
                newest_backup,
                ext: OpaqueExtensions::default(),
            })
            .collect()
    }

    /// The signed pkarr packet that parks this account's locator key at seal `generation`
    /// while no restore runs: its record is the generation alone. A device restoring from the
    /// words reads it to seal its locator for the current friends only, and every friend
    /// republishes it as it looks the key up, so it outlives the account's last device.
    pub fn sign_generation_packet(
        &self,
        generation: u32,
        issued_at_ms: u64,
    ) -> Result<Vec<u8>, CryptoError> {
        let timestamp_us = issued_at_ms
            .checked_mul(1000)
            .ok_or(CryptoError::InvalidProtocolBody)?;
        pkarr_txt_packet(
            &self.locator,
            RESTORE_LOCATOR_RECORD_NAME,
            &BASE64URL_NOPAD.encode(&generation.to_be_bytes()),
            timestamp_us,
        )
    }

    /// The complete signed pkarr packet carrying `body` sealed, under [`Self::locator_key`], its
    /// timestamp the body's issue time. Net receives only these public bytes.
    pub fn sign_locator_packet(
        &self,
        body: &RestoreLocatorBody,
        generation: u32,
        entropy: &mut impl EntropySource,
    ) -> Result<Vec<u8>, CryptoError> {
        if body.account_id != self.account {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let mut sealed =
            encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
        let mut nonce = [0_u8; SEAL_NONCE_BYTES];
        entropy.fill(&mut nonce)?;
        let seal_key = self.seal_key_for(generation);
        let cipher = XChaCha20Poly1305::new_from_slice(&seal_key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?;
        let tag = cipher
            .encrypt_inout_detached(
                &XNonce::from(nonce),
                &seal_aad(&self.locator_key(), generation),
                (&mut sealed[..]).into(),
            )
            .map_err(|_| CryptoError::PayloadEncryptionFailed)?;
        let mut record =
            Vec::with_capacity(GENERATION_BYTES + SEAL_NONCE_BYTES + sealed.len() + SEAL_TAG_BYTES);
        record.extend_from_slice(&generation.to_be_bytes());
        record.extend_from_slice(&nonce);
        record.extend_from_slice(&sealed);
        record.extend_from_slice(tag.as_ref());
        let timestamp_us = body
            .issued_at_ms
            .checked_mul(1000)
            .ok_or(CryptoError::InvalidProtocolBody)?;
        pkarr_txt_packet(
            &self.locator,
            RESTORE_LOCATOR_RECORD_NAME,
            &BASE64URL_NOPAD.encode(&record),
            timestamp_us,
        )
    }

    /// The locator body `sealed` (a record's decoded TXT payload) carries, whatever generation
    /// it was sealed at: the account's own devices tell a live restore of the account from one
    /// that ended.
    pub fn open_locator(&self, sealed: &[u8]) -> Result<RestoreLocatorBody, CryptoError> {
        let Some(RestoreRecordKind::Locator(generation)) = restore_record_kind(sealed) else {
            return Err(CryptoError::PayloadDecryptionFailed);
        };
        open_sealed_locator(
            &self.seal_key_for(generation),
            generation,
            &self.locator_key(),
            self.account,
            sealed,
        )
    }

    /// Whether `hint`'s proof is the one its holder account's secret makes for this account's
    /// restore at `claimant_endpoint_id`, whose locator is sealed at `sealed_generation`. Only a
    /// friend this account granted produces it, and only with a grant of that generation or a
    /// later one (RT-2): a friend removed before the seal's generation holds none.
    #[must_use]
    pub fn verify_holder_hint(
        &self,
        hint: &RecoveryHolderHint,
        claimant_endpoint_id: IrohEndpointId,
        now_ms: u64,
        sealed_generation: u32,
    ) -> bool {
        if hint.recovered_account_id != self.account
            || hint.holder_account_id == self.account
            || hint.grant_expires_at_ms <= now_ms
            || hint.grant_generation < sealed_generation
        {
            return false;
        }
        let secret = self.holder_secret(
            hint.holder_account_id,
            hint.grant_expires_at_ms,
            hint.grant_generation,
        );
        // `blake3::Hash` compares in constant time.
        blake3::keyed_hash(&secret, &hint.proof_transcript(claimant_endpoint_id))
            == blake3::Hash::from(hint.holder_proof)
    }
}

impl fmt::Debug for RestoreRendezvousSecrets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RestoreRendezvousSecrets")
            .field("account", &self.account)
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}

/// What one locator record (a decoded TXT payload) holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreRecordKind {
    /// No restore runs; the account's friends are on this seal generation.
    Parked(u32),
    /// A restore's sealed locator, sealed at this generation.
    Locator(u32),
}

impl RestoreRecordKind {
    /// The seal generation the record names.
    #[must_use]
    pub const fn generation(self) -> u32 {
        match self {
            Self::Parked(generation) | Self::Locator(generation) => generation,
        }
    }
}

/// The kind of `record` and its seal generation; `None` for a record of neither layout.
#[must_use]
pub fn restore_record_kind(record: &[u8]) -> Option<RestoreRecordKind> {
    let generation = u32::from_be_bytes(record.get(..GENERATION_BYTES)?.try_into().ok()?);
    if record.len() == GENERATION_BYTES {
        return Some(RestoreRecordKind::Parked(generation));
    }
    (record.len() > GENERATION_BYTES + SEAL_NONCE_BYTES + SEAL_TAG_BYTES
        && record.len() <= RESTORE_LOCATOR_SEALED_BYTES)
        .then_some(RestoreRecordKind::Locator(generation))
}

/// The locator body `sealed` (a record's decoded TXT payload) carries, opened with `grant`'s
/// seal key stepped down to the record's generation; refused for a record sealed above the
/// grant's generation or in another grant epoch, and unless it is `grant.owner`'s.
pub fn open_restore_locator(
    grant: &RestoreRendezvousGrant,
    sealed: &[u8],
) -> Result<RestoreLocatorBody, CryptoError> {
    let Some(RestoreRecordKind::Locator(generation)) = restore_record_kind(sealed) else {
        return Err(CryptoError::PayloadDecryptionFailed);
    };
    if generation > grant.generation
        || hub_core::restore_locator::restore_seal_epoch(generation)
            != hub_core::restore_locator::restore_seal_epoch(grant.generation)
    {
        return Err(CryptoError::PayloadDecryptionFailed);
    }
    open_sealed_locator(
        &step_down_seal_key(&grant.seal_key, grant.generation - generation),
        generation,
        &grant.locator_key,
        grant.owner,
        sealed,
    )
}

/// Opens a record of the locator layout with the seal key of its own `generation`.
fn open_sealed_locator(
    seal_key: &[u8; 32],
    generation: u32,
    locator_key: &[u8; 32],
    account: AccountId,
    sealed: &[u8],
) -> Result<RestoreLocatorBody, CryptoError> {
    let (_, sealed) = sealed.split_at(GENERATION_BYTES);
    let (nonce, rest) = sealed.split_at(SEAL_NONCE_BYTES);
    let (ciphertext, tag) = rest.split_at(rest.len() - SEAL_TAG_BYTES);
    let nonce: [u8; SEAL_NONCE_BYTES] = nonce
        .try_into()
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    let tag: [u8; SEAL_TAG_BYTES] = tag
        .try_into()
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    XChaCha20Poly1305::new_from_slice(&seal_key[..])
        .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?
        .decrypt_inout_detached(
            &XNonce::from(nonce),
            &seal_aad(locator_key, generation),
            (&mut plaintext[..]).into(),
            &Tag::from(tag),
        )
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    let body: RestoreLocatorBody =
        decode_canonical_body(&plaintext).map_err(|_| CryptoError::InvalidProtocolBody)?;
    if body.account_id != account {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(body)
}

/// The proof a hint from `grant.holder` carries for the restore at `claimant_endpoint_id`.
#[must_use]
pub fn restore_holder_proof(
    grant: &RestoreRendezvousGrant,
    hint: &RecoveryHolderHint,
    claimant_endpoint_id: IrohEndpointId,
) -> [u8; 32] {
    *blake3::keyed_hash(
        &grant.holder_secret,
        &hint.proof_transcript(claimant_endpoint_id),
    )
    .as_bytes()
}

/// The owner's account root signed this grant. The owner's account id is its root public key.
pub fn verify_restore_rendezvous_grant(
    signed: &SignedRestoreRendezvousGrant,
) -> Result<(), CryptoError> {
    signed
        .grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    crate::signing::verify_canonical(
        Ed25519PublicKey::from_bytes(*signed.grant.owner.as_bytes()),
        hub_core::domains::SignatureDomain::RestoreRendezvousGrant,
        &signed.grant,
        signed.root_signature,
    )
}

/// HPKE info of a held grant's sealed secrets.
const HELD_GRANT_INFO: &[u8] = b"hub.held-restore-rendezvous-grant.v1";
/// Domain of a held grant's associated data.
const HELD_GRANT_AAD: &[u8] = b"hub.held-restore-rendezvous-grant-aad.v1";

/// A friend's grant as this device keeps it: the public parts in the clear, each secret sealed
/// to this device's own encryption key, bound to the owner, holder, locator key, secret role
/// and device, as `crate::seal_join_link_key` seals a link seed. `Debug` shows no ciphertext.
#[derive(Clone, PartialEq, Eq)]
pub struct SealedRendezvousGrant {
    pub owner: AccountId,
    pub holder: AccountId,
    pub locator_key: [u8; 32],
    /// When the grant stops authorizing hints.
    pub expires_at_ms: u64,
    /// The grant's seal generation.
    pub generation: u32,
    /// RT-12: the newest backup version the owner's root signed into the grant.
    pub newest_backup: Option<AccountBackupVersion>,
    pub device_id: DeviceId,
    pub device_generation: u32,
    /// The seal key, sealed: encapsulated key and ciphertext.
    pub seal_key: ([u8; 32], [u8; 48]),
    /// The holder secret, sealed: encapsulated key and ciphertext.
    pub holder_secret: ([u8; 32], [u8; 48]),
}

impl fmt::Debug for SealedRendezvousGrant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedRendezvousGrant")
            .field("owner", &self.owner)
            .field("holder", &self.holder)
            .field("device_id", &self.device_id)
            .field("device_generation", &self.device_generation)
            .finish_non_exhaustive()
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "every bound public field of the held grant is named"
)]
fn held_grant_aad(
    owner: AccountId,
    holder: AccountId,
    locator_key: &[u8; 32],
    expires_at_ms: u64,
    seal_generation: u32,
    newest_backup: Option<AccountBackupVersion>,
    role: u8,
    device_id: DeviceId,
    generation: u32,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(
        HELD_GRANT_AAD.len()
            + 32 * 4
            + 8
            + 4
            + hub_core::restore_locator::NEWEST_BACKUP_BYTES
            + 1
            + 4,
    );
    aad.extend_from_slice(HELD_GRANT_AAD);
    aad.extend_from_slice(owner.as_bytes());
    aad.extend_from_slice(holder.as_bytes());
    aad.extend_from_slice(locator_key);
    aad.extend_from_slice(&expires_at_ms.to_be_bytes());
    aad.extend_from_slice(&seal_generation.to_be_bytes());
    aad.extend_from_slice(&hub_core::restore_locator::newest_backup_bytes(
        newest_backup,
    ));
    aad.push(role);
    aad.extend_from_slice(device_id.as_bytes());
    aad.extend_from_slice(&generation.to_be_bytes());
    aad
}

/// Seals `grant`'s secrets to `device`'s own encryption key (see [`SealedRendezvousGrant`]).
pub fn seal_rendezvous_grant(
    device: &DeviceKeyBundle,
    grant: &RestoreRendezvousGrant,
    entropy: &mut impl EntropySource,
) -> Result<SealedRendezvousGrant, CryptoError> {
    let mut seal = |role: u8, secret: &[u8; 32]| {
        wrap_key_with_info(
            device.encryption_key().public_key(),
            secret,
            HELD_GRANT_INFO,
            &held_grant_aad(
                grant.owner,
                grant.holder,
                &grant.locator_key,
                grant.expires_at_ms,
                grant.generation,
                grant.newest_backup,
                role,
                device.device_id(),
                device.generation(),
            ),
            &mut *entropy,
        )
    };
    let seal_key = seal(1, &grant.seal_key)?;
    let holder_secret = seal(2, &grant.holder_secret)?;
    Ok(SealedRendezvousGrant {
        owner: grant.owner,
        holder: grant.holder,
        locator_key: grant.locator_key,
        expires_at_ms: grant.expires_at_ms,
        generation: grant.generation,
        newest_backup: grant.newest_backup,
        device_id: device.device_id(),
        device_generation: device.generation(),
        seal_key,
        holder_secret,
    })
}

/// Opens a grant [`seal_rendezvous_grant`] sealed on `device`; refused on any other device or
/// device generation.
pub fn open_rendezvous_grant(
    device: &DeviceKeyBundle,
    sealed: &SealedRendezvousGrant,
) -> Result<RestoreRendezvousGrant, CryptoError> {
    if sealed.device_id != device.device_id() || sealed.device_generation != device.generation() {
        return Err(CryptoError::KeyUnwrapFailed);
    }
    let open = |role: u8, (encapsulated, ciphertext): &([u8; 32], [u8; 48])| {
        unwrap_key_with_info(
            device.encryption_key().recipient_secret(),
            encapsulated,
            ciphertext,
            HELD_GRANT_INFO,
            &held_grant_aad(
                sealed.owner,
                sealed.holder,
                &sealed.locator_key,
                sealed.expires_at_ms,
                sealed.generation,
                sealed.newest_backup,
                role,
                device.device_id(),
                device.generation(),
            ),
        )
    };
    let seal_key = open(1, &sealed.seal_key)?;
    let holder_secret = open(2, &sealed.holder_secret)?;
    let grant = RestoreRendezvousGrant {
        version: WireVersion::new(),
        owner: sealed.owner,
        holder: sealed.holder,
        locator_key: sealed.locator_key,
        seal_key: *seal_key,
        holder_secret: *holder_secret,
        expires_at_ms: sealed.expires_at_ms,
        generation: sealed.generation,
        newest_backup: sealed.newest_backup,
        ext: OpaqueExtensions::default(),
    };
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    Ok(grant)
}

fn seal_aad(locator_key: &[u8; 32], generation: u32) -> Vec<u8> {
    let mut aad = Vec::with_capacity(LOCATOR_SEAL_AAD.len() + 32 + GENERATION_BYTES);
    aad.extend_from_slice(LOCATOR_SEAL_AAD);
    aad.extend_from_slice(locator_key);
    aad.extend_from_slice(&generation.to_be_bytes());
    aad
}

/// `key` stepped `steps` generations down the seal chain (see `seal_key_for`).
fn step_down_seal_key(key: &[u8; 32], steps: u32) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new(*key);
    for _ in 0..steps {
        *key = blake3::derive_key(SEAL_STEP_CONTEXT, &key[..]);
    }
    key
}

/// A BEP44 pkarr packet whose DNS message holds one TXT record `record_name` under the signing
/// key's own origin, with `text` split into 255-character strings, signed at `timestamp_us`.
pub(crate) fn pkarr_txt_packet(
    signing: &SigningSecret,
    record_name: &str,
    text: &str,
    timestamp_us: u64,
) -> Result<Vec<u8>, CryptoError> {
    let public = signing.public_key().into_bytes();
    // z-base32 uses the same MSB-first bit stream as ordinary base32.
    const ALPHABET: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
    let mut origin = String::new();
    let mut bits = 0u32;
    let mut remaining = 0u8;
    for byte in public {
        bits = (bits << 8) | u32::from(byte);
        remaining += 8;
        while remaining >= 5 {
            remaining -= 5;
            origin.push(ALPHABET[((bits >> remaining) & 31) as usize] as char);
        }
    }
    if remaining > 0 {
        origin.push(ALPHABET[((bits << (5 - remaining)) & 31) as usize] as char);
    }
    let mut dns = vec![0, 0, 0x80, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    for label in [record_name, origin.as_str()] {
        dns.push(u8::try_from(label.len()).map_err(|_| CryptoError::InvalidProtocolBody)?);
        dns.extend(label.as_bytes());
    }
    dns.push(0);
    dns.extend([0, 16, 0, 1]);
    dns.extend(LOCATOR_RECORD_TTL_S.to_be_bytes());
    let length = text.len() + text.len().div_ceil(255);
    dns.extend(
        u16::try_from(length)
            .map_err(|_| CryptoError::InvalidProtocolBody)?
            .to_be_bytes(),
    );
    for chunk in text.as_bytes().chunks(255) {
        dns.push(chunk.len() as u8);
        dns.extend(chunk);
    }
    if dns.len() > MAX_PKARR_DNS_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut signable = format!("3:seqi{timestamp_us}e1:v{}:", dns.len()).into_bytes();
    signable.extend(&dns);
    let mut packet = public.to_vec();
    packet.extend(signing.sign(&signable).as_bytes());
    packet.extend(timestamp_us.to_be_bytes());
    packet.extend(dns);
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AccountMnemonic;
    use hub_core::manifest::{DirectAddresses, RelayUrls};

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                         abandon abandon about";
    const OTHER_WORDS: &str = "legal winner thank year wave sausage worth useful legal winner \
                               thank yellow";

    struct Counter(u8);
    impl EntropySource for Counter {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), crate::EntropyError> {
            for byte in destination {
                self.0 = self.0.wrapping_add(1);
                *byte = self.0;
            }
            Ok(())
        }
    }

    fn secrets(words: &str) -> RestoreRendezvousSecrets {
        let mnemonic = AccountMnemonic::import(words).unwrap();
        let secrets = mnemonic.derive_restore_rendezvous().unwrap();
        assert_eq!(
            secrets.account_id(),
            mnemonic.derive_root_signing_key().unwrap().account_id()
        );
        secrets
    }

    /// The decoded TXT payload of `packet`'s one record: after the DNS message's fixed header,
    /// the record's name labels and its type, class and TTL come its strings, each with a
    /// length byte.
    fn locator_record(packet: &[u8]) -> Vec<u8> {
        let dns = &packet[32 + 64 + 8..];
        let mut offset = 12;
        while dns[offset] != 0 {
            offset += 1 + usize::from(dns[offset]);
        }
        offset += 1 + 4 + 4;
        let rdlength = usize::from(u16::from_be_bytes([dns[offset], dns[offset + 1]]));
        offset += 2;
        let mut text = Vec::new();
        let end = offset + rdlength;
        while offset < end {
            let len = usize::from(dns[offset]);
            text.extend_from_slice(&dns[offset + 1..offset + 1 + len]);
            offset += 1 + len;
        }
        BASE64URL_NOPAD.decode(&text).unwrap()
    }

    fn body(account: AccountId) -> RestoreLocatorBody {
        RestoreLocatorBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            claimant_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            nonce: [0x77; 32],
            issued_at_ms: 1_000,
            expires_at_ms: 301_000,
            direct_addresses: DirectAddresses::new(vec![]).unwrap(),
            relay_urls: RelayUrls::new(vec![]).unwrap(),
        }
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn rendezvous_labels_are_exact_and_the_secrets_follow_the_words() {
        assert_eq!(RENDEZVOUS_HKDF_SALT, b"hub.restore-rendezvous.v1");
        assert_eq!(LOCATOR_SIGNING_INFO, b"m/hub/1/restore-locator-signing");
        assert_eq!(LOCATOR_SEAL_INFO, b"m/hub/1/restore-locator-seal");
        assert_eq!(HOLDER_ROOT_INFO, b"m/hub/1/restore-holder-root");
        let first = secrets(WORDS);
        let again = secrets(WORDS);
        let other = secrets(OTHER_WORDS);
        assert_eq!(first.locator_key(), again.locator_key());
        assert_ne!(first.locator_key(), other.locator_key());
        assert_ne!(&first.locator_key(), first.account_id().as_bytes());
        let friend = AccountId::from_bytes([9; 32]);
        assert_eq!(
            first.grant_for_until(friend, 1_000_000, 0).unwrap(),
            again.grant_for_until(friend, 1_000_000, 0).unwrap()
        );
        assert!(first.grant_for(first.account_id()).is_err());
        assert_ne!(
            first.grant_for(friend).unwrap().holder_secret,
            first
                .grant_for(AccountId::from_bytes([10; 32]))
                .unwrap()
                .holder_secret
        );
        assert!(!format!("{first:?}").contains(&format!("{:?}", *first.seal_key)));
    }

    /// The locator key is not derivable from the account id alone: the record lives under a
    /// key that only the words (or a grant) give, and the account id, nonce and claimant never
    /// appear in the published bytes.
    #[test]
    fn the_locator_record_names_nothing_a_relay_can_link_to_the_account() {
        let owner = secrets(WORDS);
        let account = owner.account_id();
        let locator = body(account);
        let packet = owner
            .sign_locator_packet(&locator, 0, &mut Counter(0))
            .unwrap();
        assert_eq!(&packet[..32], &owner.locator_key());
        assert!(!contains(&packet, account.as_bytes()));
        assert!(!contains(&packet, &locator.nonce));
        assert!(!contains(&packet, locator.claimant_endpoint_id.as_bytes()));
        let text = BASE64URL_NOPAD.encode(account.as_bytes());
        assert!(!contains(&packet, text.as_bytes()));

        let grant = owner
            .grant_for_until(AccountId::from_bytes([9; 32]), 1_000_000, 0)
            .unwrap();
        let sealed = locator_record(&packet);
        assert_eq!(open_restore_locator(&grant, &sealed).unwrap(), locator);

        let stranger = secrets(OTHER_WORDS)
            .grant_for_until(AccountId::from_bytes([9; 32]), 1_000_000, 0)
            .unwrap();
        assert!(open_restore_locator(&stranger, &sealed).is_err());
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(open_restore_locator(&grant, &tampered).is_err());
        let mut wrong_key = grant.clone();
        wrong_key.locator_key = [5; 32];
        assert!(open_restore_locator(&wrong_key, &sealed).is_err());
        assert!(
            owner
                .sign_locator_packet(&body(AccountId::from_bytes([1; 32])), 0, &mut Counter(0))
                .is_err()
        );
    }

    #[test]
    fn only_the_owner_root_signs_a_grant_a_friend_accepts() {
        let mnemonic = AccountMnemonic::import(WORDS).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let owner = secrets(WORDS);
        let grant = owner.grant_for(AccountId::from_bytes([9; 32])).unwrap();
        let signed = root.sign_restore_rendezvous_grant(grant.clone()).unwrap();
        verify_restore_rendezvous_grant(&signed).unwrap();

        // Another key -- a sibling device's, or another account's root -- cannot sign it.
        let other = AccountMnemonic::import(OTHER_WORDS)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        assert!(other.sign_restore_rendezvous_grant(grant.clone()).is_err());
        let mut forged_grant = grant.clone();
        forged_grant.owner = other.account_id();
        let forged = other.sign_restore_rendezvous_grant(forged_grant).unwrap();
        let mut moved = forged.clone();
        moved.grant.owner = owner.account_id();
        assert!(verify_restore_rendezvous_grant(&moved).is_err());
        let mut changed = signed.clone();
        changed.grant.locator_key = [5; 32];
        assert!(verify_restore_rendezvous_grant(&changed).is_err());
        let mut changed = signed;
        changed.grant.holder_secret = [6; 32];
        assert!(verify_restore_rendezvous_grant(&changed).is_err());
    }

    #[test]
    fn a_held_grant_opens_only_on_the_device_that_sealed_it() {
        let grant = secrets(WORDS)
            .grant_for(AccountId::from_bytes([9; 32]))
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut Counter(10)).unwrap();
        let other = DeviceKeyBundle::generate(1, &mut Counter(90)).unwrap();
        let sealed = seal_rendezvous_grant(&device, &grant, &mut Counter(40)).unwrap();
        for secret in [grant.seal_key, grant.holder_secret] {
            for (encapsulated, ciphertext) in [sealed.seal_key, sealed.holder_secret] {
                assert!(!contains(&encapsulated, &secret) && !contains(&ciphertext, &secret));
            }
        }
        assert_eq!(open_rendezvous_grant(&device, &sealed).unwrap(), grant);
        assert!(open_rendezvous_grant(&other, &sealed).is_err());
        let mut moved = sealed.clone();
        moved.owner = AccountId::from_bytes([8; 32]);
        assert!(open_rendezvous_grant(&device, &moved).is_err());
        let mut swapped = sealed;
        std::mem::swap(&mut swapped.seal_key, &mut swapped.holder_secret);
        assert!(open_rendezvous_grant(&device, &swapped).is_err());
    }

    /// RT-12: a held grant keeps the newest backup version the owner's root signed into it,
    /// bound to its sealed secrets.
    #[test]
    fn a_held_grant_keeps_its_newest_backup_anchor() {
        let mut grant = secrets(WORDS)
            .grant_for(AccountId::from_bytes([9; 32]))
            .unwrap();
        grant.newest_backup = Some(hub_core::account_backup::AccountBackupVersion {
            counter: 12,
            author_device_id: hub_core::ids::DeviceId::from_bytes([3; 32]),
        });
        let device = DeviceKeyBundle::generate(1, &mut Counter(10)).unwrap();
        let sealed = seal_rendezvous_grant(&device, &grant, &mut Counter(40)).unwrap();
        assert_eq!(open_rendezvous_grant(&device, &sealed).unwrap(), grant);
        let mut lowered = sealed;
        lowered.newest_backup = None;
        assert!(
            open_rendezvous_grant(&device, &lowered).is_err(),
            "a held grant's anchor cannot be dropped on disk"
        );
    }

    /// A grant is bound to its expiry: the holder secret changes when it is
    /// renewed, an expired grant's hint is refused, and an old grant cannot be
    /// presented as a renewed one.
    #[test]
    fn grants_expire_and_are_bound_to_their_expiry() {
        let owner = secrets(WORDS);
        let friend = AccountId::from_bytes([9; 32]);
        let claimant = IrohEndpointId::from_bytes([4; 32]);
        let first = owner.grant_for_until(friend, 1_000_000, 0).unwrap();
        let renewed = owner.grant_for_until(friend, 2_000_000, 0).unwrap();
        assert_ne!(first.holder_secret, renewed.holder_secret);
        let mut hint = RecoveryHolderHint {
            ext: Default::default(),
            version: WireVersion::new(),
            recovered_account_id: owner.account_id(),
            holder_account_id: friend,
            restore_nonce: [0x77; 32],
            grant_expires_at_ms: first.expires_at_ms,
            grant_generation: 0,
            newest_backup: None,
            holder_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            expires_at_ms: 300_000,
            direct_addresses: DirectAddresses::new(vec![]).unwrap(),
            relay_urls: RelayUrls::new(vec![]).unwrap(),
            holder_proof: [1; 32],
        };
        hint.holder_proof = restore_holder_proof(&first, &hint, claimant);
        assert!(owner.verify_holder_hint(&hint, claimant, 999_999, 0));
        assert!(!owner.verify_holder_hint(&hint, claimant, 1_000_000, 0));
        hint.grant_expires_at_ms = 2_000_000;
        hint.holder_proof = restore_holder_proof(&first, &hint, claimant);
        assert!(!owner.verify_holder_hint(&hint, claimant, 999_999, 0));

        // A grant issued now still answers a restore 180 days after the last
        // renewal, and its seal key does not depend on when it was issued.
        let now = hub_core::time::unix_now_ms_saturating();
        let long = owner.grant_for(friend).unwrap();
        assert!(long.expires_at_ms >= now + 180 * 24 * 60 * 60 * 1_000);
        let later = owner
            .grant_for_until(friend, long.expires_at_ms + 1, 0)
            .unwrap();
        assert_eq!(long.seal_key, later.seal_key);
        assert_eq!(long.seal_key, *owner.seal_key_for(0));
    }

    /// RT-2: a friend removed at the 0 -> 1 rotation keeps its generation-0 grant. However it
    /// learns of a restore sealed at generation 1 (a stale parked record it republished, a
    /// locator it read earlier), its hint never proves it a friend of that restore.
    #[test]
    fn a_hint_from_a_grant_below_the_sealed_generation_is_refused() {
        let owner = secrets(WORDS);
        let account = owner.account_id();
        let removed = AccountId::from_bytes([9; 32]);
        let expires = 10_000_000;
        let old_grant = owner.grant_for_until(removed, expires, 0).unwrap();
        let current = owner.grant_for_until(removed, expires, 1).unwrap();
        let claimant = IrohEndpointId::from_bytes([4; 32]);
        let hint_of = |grant: &RestoreRendezvousGrant| {
            let mut hint = RecoveryHolderHint {
                version: WireVersion::new(),
                recovered_account_id: account,
                holder_account_id: removed,
                restore_nonce: [0x77; 32],
                grant_expires_at_ms: grant.expires_at_ms,
                grant_generation: grant.generation,
                newest_backup: None,
                holder_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
                expires_at_ms: 2_000,
                direct_addresses: DirectAddresses::new(vec![]).unwrap(),
                relay_urls: RelayUrls::new(vec![]).unwrap(),
                holder_proof: [0; 32],
                ext: OpaqueExtensions::default(),
            };
            hint.holder_proof = restore_holder_proof(grant, &hint, claimant);
            hint
        };
        assert!(
            !owner.verify_holder_hint(&hint_of(&old_grant), claimant, 1_500, 1),
            "a revoked generation-0 grant never answers a restore sealed at 1"
        );
        assert!(owner.verify_holder_hint(&hint_of(&current), claimant, 1_500, 1));
        assert!(
            owner.verify_holder_hint(&hint_of(&old_grant), claimant, 1_500, 0),
            "a restore sealed at 0 still takes a generation-0 friend"
        );
    }

    /// A grant opens locators sealed at its own seal generation or below and never above, so
    /// moving the current friends to a new generation shuts a former friend's grant out of
    /// every later restore while a friend not yet moved still opens a stepped-down locator.
    #[test]
    fn a_grant_opens_its_generation_and_below_but_never_above() {
        let owner = secrets(WORDS);
        let friend = AccountId::from_bytes([9; 32]);
        let expires = hub_core::time::unix_now_ms_saturating() + 1_000_000;
        let former = owner.grant_for_until(friend, expires, 1).unwrap();
        let current = owner.grant_for_until(friend, expires, 2).unwrap();
        assert_ne!(former.seal_key, current.seal_key);
        let locator = body(owner.account_id());
        let sealed_at = |generation: u32| {
            let packet = owner
                .sign_locator_packet(&locator, generation, &mut Counter(0))
                .unwrap();
            let record = locator_record(&packet);
            assert_eq!(
                restore_record_kind(&record),
                Some(RestoreRecordKind::Locator(generation))
            );
            record
        };
        for generation in 0..=2 {
            assert_eq!(
                open_restore_locator(&current, &sealed_at(generation)).unwrap(),
                locator
            );
        }
        // The account's own devices open its locator at any generation, in any epoch, and no
        // other account's.
        let next_epoch = hub_core::restore_locator::RESTORE_SEAL_GENERATIONS;
        for generation in [0, 2, 9, next_epoch, next_epoch + 1] {
            assert_eq!(owner.open_locator(&sealed_at(generation)).unwrap(), locator);
        }
        assert!(
            secrets("legal winner thank year wave sausage worth useful legal winner thank yellow")
                .open_locator(&sealed_at(2))
                .is_err()
        );
        assert!(owner.open_locator(&next_epoch.to_be_bytes()).is_err());
        assert_eq!(
            open_restore_locator(&former, &sealed_at(1)).unwrap(),
            locator
        );
        assert!(
            open_restore_locator(&former, &sealed_at(2)).is_err(),
            "a former friend's grant opens no newer generation"
        );
        // The record's generation is bound: relabelling a gen-1 record as gen 0 fails.
        let mut relabelled = sealed_at(1);
        relabelled[..4].copy_from_slice(&0_u32.to_be_bytes());
        assert!(open_restore_locator(&current, &relabelled).is_err());

        let parked = owner.sign_generation_packet(2, 1_000).unwrap();
        assert_eq!(
            restore_record_kind(&locator_record(&parked)),
            Some(RestoreRecordKind::Parked(2))
        );
        assert!(open_restore_locator(&current, &locator_record(&parked)).is_err());
    }

    /// Past the old 65,536-generation wall: the generation after an epoch's last step opens the
    /// next epoch, whose locators no grant of the old epoch opens -- not even the old epoch's
    /// last, highest generation -- while the new epoch's grants step down within it as before.
    #[test]
    fn revocation_keeps_working_past_the_last_step_of_an_epoch() {
        let owner = secrets(WORDS);
        let friend = AccountId::from_bytes([9; 32]);
        let expires = hub_core::time::unix_now_ms_saturating() + 1_000_000;
        let last_of_first = hub_core::restore_locator::RESTORE_SEAL_GENERATIONS - 1;
        let first_of_next = last_of_first + 1;
        let old = owner
            .grant_for_until(friend, expires, last_of_first)
            .unwrap();
        let new = owner
            .grant_for_until(friend, expires, first_of_next + 1)
            .unwrap();
        assert!(encode_canonical_body(&old).is_ok() && encode_canonical_body(&new).is_ok());
        let locator = body(owner.account_id());
        let sealed_at = |generation: u32| {
            locator_record(
                &owner
                    .sign_locator_packet(&locator, generation, &mut Counter(0))
                    .unwrap(),
            )
        };
        assert_eq!(
            open_restore_locator(&old, &sealed_at(last_of_first)).unwrap(),
            locator
        );
        assert!(
            open_restore_locator(&old, &sealed_at(first_of_next)).is_err(),
            "an old epoch's grant opens nothing of the next epoch"
        );
        for generation in [first_of_next, first_of_next + 1] {
            assert_eq!(
                open_restore_locator(&new, &sealed_at(generation)).unwrap(),
                locator
            );
        }
        assert!(
            open_restore_locator(&new, &sealed_at(last_of_first)).is_err(),
            "a new epoch's grant opens nothing of the old epoch"
        );
        assert_eq!(
            restore_record_kind(&locator_record(
                &owner.sign_generation_packet(u32::MAX, 1_000).unwrap()
            )),
            Some(RestoreRecordKind::Parked(u32::MAX))
        );
    }

    #[test]
    fn only_the_granted_friend_proves_a_hint_for_this_restore() {
        let owner = secrets(WORDS);
        let friend = AccountId::from_bytes([9; 32]);
        let grant = owner.grant_for(friend).unwrap();
        let claimant = IrohEndpointId::from_bytes([4; 32]);
        let mut hint = RecoveryHolderHint {
            ext: Default::default(),
            version: WireVersion::new(),
            recovered_account_id: owner.account_id(),
            holder_account_id: friend,
            restore_nonce: [0x77; 32],
            grant_expires_at_ms: grant.expires_at_ms,
            grant_generation: grant.generation,
            newest_backup: None,
            holder_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            expires_at_ms: 300_000,
            direct_addresses: DirectAddresses::new(vec![]).unwrap(),
            relay_urls: RelayUrls::new(vec![]).unwrap(),
            holder_proof: [1; 32],
        };
        assert!(!owner.verify_holder_hint(&hint, claimant, hint.grant_expires_at_ms - 1, 0));
        hint.holder_proof = restore_holder_proof(&grant, &hint, claimant);
        assert!(owner.verify_holder_hint(&hint, claimant, hint.grant_expires_at_ms - 1, 0));
        assert!(!owner.verify_holder_hint(
            &hint,
            IrohEndpointId::from_bytes([5; 32]),
            hint.grant_expires_at_ms - 1,
            0
        ));

        // A friend cannot answer as another friend, nor a grant of another account as this one.
        let mut as_other = hint.clone();
        as_other.holder_account_id = AccountId::from_bytes([10; 32]);
        as_other.holder_proof = restore_holder_proof(&grant, &as_other, claimant);
        assert!(!owner.verify_holder_hint(
            &as_other,
            claimant,
            as_other.grant_expires_at_ms - 1,
            0
        ));
        let stranger = secrets(OTHER_WORDS).grant_for(friend).unwrap();
        let mut forged = hint.clone();
        forged.holder_proof = restore_holder_proof(&stranger, &forged, claimant);
        assert!(!owner.verify_holder_hint(&forged, claimant, forged.grant_expires_at_ms - 1, 0));
        let mut moved = hint;
        moved.restore_nonce = [0x78; 32];
        assert!(!owner.verify_holder_hint(&moved, claimant, moved.grant_expires_at_ms - 1, 0));
    }
}

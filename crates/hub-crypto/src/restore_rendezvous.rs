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
use std::fmt;

use chacha20poly1305::{
    Tag, XChaCha20Poly1305, XNonce,
    aead::{AeadInOut, KeyInit},
};
use data_encoding::BASE64URL_NOPAD;
use hkdf::Hkdf;
use hub_core::{
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, IrohEndpointId},
    restore_locator::{
        RESTORE_LOCATOR_RECORD_NAME, RESTORE_LOCATOR_SEALED_BYTES, RecoveryHolderHint,
        RestoreLocatorBody, RestoreRendezvousGrant,
    },
    wire::WireVersion,
};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::{CryptoError, EntropySource, provider::SigningSecret};

const RENDEZVOUS_HKDF_SALT: &[u8] = b"hub.restore-rendezvous.v1";
const LOCATOR_SIGNING_INFO: &[u8] = b"m/hub/1/restore-locator-signing";
const LOCATOR_SEAL_INFO: &[u8] = b"m/hub/1/restore-locator-seal";
const HOLDER_ROOT_INFO: &[u8] = b"m/hub/1/restore-holder-root";
const LOCATOR_SEAL_AAD: &[u8] = b"hub.restore-locator-seal.v1";
const SEAL_NONCE_BYTES: usize = 24;
const SEAL_TAG_BYTES: usize = 16;
/// The DNS TTL of a locator record, its lifetime.
const LOCATOR_RECORD_TTL_S: u32 = 300;
/// pkarr's bound on one packet's DNS message.
const MAX_PKARR_DNS_BYTES: usize = 1_000;

/// The restore rendezvous secrets of one account (see the module doc). `Debug` hides them.
pub struct RestoreRendezvousSecrets {
    account: AccountId,
    locator: SigningSecret,
    seal_key: Zeroizing<[u8; 32]>,
    holder_root: Zeroizing<[u8; 32]>,
}

impl RestoreRendezvousSecrets {
    /// Derives the secrets from the BIP39 seed of `account`'s recovery words.
    pub(crate) fn derive(seed: &[u8], account: AccountId) -> Result<Self, CryptoError> {
        let (mut prk, hkdf) = Hkdf::<Sha256>::extract(Some(RENDEZVOUS_HKDF_SALT), seed);
        prk.as_mut_slice().zeroize();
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

    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account
    }

    /// The pkarr key the restore locator lives under.
    #[must_use]
    pub fn locator_key(&self) -> [u8; 32] {
        self.locator.public_key().into_bytes()
    }

    fn holder_secret(&self, holder: AccountId) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(*blake3::keyed_hash(&self.holder_root, holder.as_bytes()).as_bytes())
    }

    /// The grant that lets the friend `holder` find and answer this account's locator.
    pub fn grant_for(&self, holder: AccountId) -> Result<RestoreRendezvousGrant, CryptoError> {
        if holder == self.account || holder.as_bytes() == &[0; 32] {
            return Err(CryptoError::InvalidProtocolBody);
        }
        Ok(RestoreRendezvousGrant {
            version: WireVersion::new(),
            owner: self.account,
            holder,
            locator_key: self.locator_key(),
            seal_key: *self.seal_key,
            holder_secret: *self.holder_secret(holder),
            ext: OpaqueExtensions::default(),
        })
    }

    /// The complete signed pkarr packet carrying `body` sealed, under [`Self::locator_key`], its
    /// timestamp the body's issue time. Net receives only these public bytes.
    pub fn sign_locator_packet(
        &self,
        body: &RestoreLocatorBody,
        entropy: &mut impl EntropySource,
    ) -> Result<Vec<u8>, CryptoError> {
        if body.account_id != self.account {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let mut sealed =
            encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
        let mut nonce = [0_u8; SEAL_NONCE_BYTES];
        entropy.fill(&mut nonce)?;
        let cipher = XChaCha20Poly1305::new_from_slice(&self.seal_key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?;
        let tag = cipher
            .encrypt_inout_detached(
                &XNonce::from(nonce),
                &seal_aad(&self.locator_key()),
                (&mut sealed[..]).into(),
            )
            .map_err(|_| CryptoError::PayloadEncryptionFailed)?;
        let mut record = Vec::with_capacity(SEAL_NONCE_BYTES + sealed.len() + SEAL_TAG_BYTES);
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

    /// Whether `hint`'s proof is the one its holder account's secret makes for this account's
    /// restore at `claimant_endpoint_id`. Only a friend this account granted produces it.
    #[must_use]
    pub fn verify_holder_hint(
        &self,
        hint: &RecoveryHolderHint,
        claimant_endpoint_id: IrohEndpointId,
    ) -> bool {
        if hint.recovered_account_id != self.account || hint.holder_account_id == self.account {
            return false;
        }
        let secret = self.holder_secret(hint.holder_account_id);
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

/// The locator body `sealed` (a record's decoded TXT payload) carries, opened with `grant`'s
/// seal key; refused unless it is `grant.owner`'s.
pub fn open_restore_locator(
    grant: &RestoreRendezvousGrant,
    sealed: &[u8],
) -> Result<RestoreLocatorBody, CryptoError> {
    if sealed.len() <= SEAL_NONCE_BYTES + SEAL_TAG_BYTES
        || sealed.len() > RESTORE_LOCATOR_SEALED_BYTES
    {
        return Err(CryptoError::PayloadDecryptionFailed);
    }
    let (nonce, rest) = sealed.split_at(SEAL_NONCE_BYTES);
    let (ciphertext, tag) = rest.split_at(rest.len() - SEAL_TAG_BYTES);
    let nonce: [u8; SEAL_NONCE_BYTES] = nonce
        .try_into()
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    let tag: [u8; SEAL_TAG_BYTES] = tag
        .try_into()
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    XChaCha20Poly1305::new_from_slice(&grant.seal_key)
        .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?
        .decrypt_inout_detached(
            &XNonce::from(nonce),
            &seal_aad(&grant.locator_key),
            (&mut plaintext[..]).into(),
            &Tag::from(tag),
        )
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    let body: RestoreLocatorBody =
        decode_canonical_body(&plaintext).map_err(|_| CryptoError::InvalidProtocolBody)?;
    if body.account_id != grant.owner {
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

fn seal_aad(locator_key: &[u8; 32]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(LOCATOR_SEAL_AAD.len() + 32);
    aad.extend_from_slice(LOCATOR_SEAL_AAD);
    aad.extend_from_slice(locator_key);
    aad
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

    fn body(account: AccountId) -> RestoreLocatorBody {
        RestoreLocatorBody {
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
            first.grant_for(friend).unwrap(),
            again.grant_for(friend).unwrap()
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
            .sign_locator_packet(&locator, &mut Counter(0))
            .unwrap();
        assert_eq!(&packet[..32], &owner.locator_key());
        assert!(!contains(&packet, account.as_bytes()));
        assert!(!contains(&packet, &locator.nonce));
        assert!(!contains(&packet, locator.claimant_endpoint_id.as_bytes()));
        let text = BASE64URL_NOPAD.encode(account.as_bytes());
        assert!(!contains(&packet, text.as_bytes()));

        let grant = owner.grant_for(AccountId::from_bytes([9; 32])).unwrap();
        // Read the TXT strings back out of the DNS message: after the fixed header, the
        // record's name labels and its type, class and TTL come its strings, each with a
        // length byte.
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
        let sealed = BASE64URL_NOPAD.decode(&text).unwrap();
        assert_eq!(open_restore_locator(&grant, &sealed).unwrap(), locator);

        let stranger = secrets(OTHER_WORDS)
            .grant_for(AccountId::from_bytes([9; 32]))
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
                .sign_locator_packet(&body(AccountId::from_bytes([1; 32])), &mut Counter(0))
                .is_err()
        );
    }

    #[test]
    fn only_the_granted_friend_proves_a_hint_for_this_restore() {
        let owner = secrets(WORDS);
        let friend = AccountId::from_bytes([9; 32]);
        let grant = owner.grant_for(friend).unwrap();
        let claimant = IrohEndpointId::from_bytes([4; 32]);
        let mut hint = RecoveryHolderHint {
            version: WireVersion::new(),
            recovered_account_id: owner.account_id(),
            holder_account_id: friend,
            restore_nonce: [0x77; 32],
            holder_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            expires_at_ms: 300_000,
            direct_addresses: DirectAddresses::new(vec![]).unwrap(),
            relay_urls: RelayUrls::new(vec![]).unwrap(),
            holder_proof: [1; 32],
        };
        assert!(!owner.verify_holder_hint(&hint, claimant));
        hint.holder_proof = restore_holder_proof(&grant, &hint, claimant);
        assert!(owner.verify_holder_hint(&hint, claimant));
        assert!(!owner.verify_holder_hint(&hint, IrohEndpointId::from_bytes([5; 32])));

        // A friend cannot answer as another friend, nor a grant of another account as this one.
        let mut as_other = hint.clone();
        as_other.holder_account_id = AccountId::from_bytes([10; 32]);
        as_other.holder_proof = restore_holder_proof(&grant, &as_other, claimant);
        assert!(!owner.verify_holder_hint(&as_other, claimant));
        let stranger = secrets(OTHER_WORDS).grant_for(friend).unwrap();
        let mut forged = hint.clone();
        forged.holder_proof = restore_holder_proof(&stranger, &forged, claimant);
        assert!(!owner.verify_holder_hint(&forged, claimant));
        let mut moved = hint;
        moved.restore_nonce = [0x78; 32];
        assert!(!owner.verify_holder_hint(&moved, claimant));
    }
}

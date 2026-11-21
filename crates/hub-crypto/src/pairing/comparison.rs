//! T49 commit-reveal human comparison words and confirmation tags.

use std::fmt;

use hub_core::{
    codec::encode_canonical_body,
    ids::PairingSessionId,
    pairing::{
        PairingComparisonCommit, PairingPreAuthorizationTranscript,
        derive_pairing_transcript_digest,
    },
    wire::{
        PairingComparisonCommitment, PairingComparisonTag, PairingConfirmationRole, PairingNonce,
        PairingTranscriptDigest,
    },
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{CryptoError, EntropySource, PairingExporterSecret};

/// The exact number of words both people compare.
pub const PAIRING_COMPARISON_WORDS: usize = 4;

/// The 2048-word list the comparison words come from, for the D2 decoys.
#[must_use]
pub fn pairing_comparison_word_list() -> &'static [&'static str; 2048] {
    bip39::Language::English.word_list()
}

/// Draws three decoys for one shown approval from the same word list, none of them a real
/// word and none repeated. The random order of the seven candidates is the UI's.
pub fn pairing_comparison_decoys<E: EntropySource>(
    words: &[&str; PAIRING_COMPARISON_WORDS],
    entropy: &mut E,
) -> Result<[&'static str; 3], CryptoError> {
    let list = pairing_comparison_word_list();
    let mut decoys = ["", "", ""];
    for slot in 0..decoys.len() {
        loop {
            let mut bytes = [0_u8; 8];
            entropy.fill(&mut bytes)?;
            // 2^64 is a multiple of 2048, so the draw is uniform.
            let candidate = list[(u64::from_be_bytes(bytes) % list.len() as u64) as usize];
            let repeated = decoys[..slot].contains(&candidate);
            if !words.contains(&candidate) && !repeated {
                decoys[slot] = candidate;
                break;
            }
        }
    }
    Ok(decoys)
}

const COMMITMENT_CONTEXT: &str = "hub.pairing-comparison-commitment.v1";
const COMMIT_DIGEST_CONTEXT: &str = "hub.pairing-comparison-commit-digest.v1";
const SECRET_CONTEXT: &str = "hub.pairing-comparison-secret.v1";
const WORDS_CONTEXT: &str = "hub.pairing-comparison-words.v1";
const CONFIRM_CONTEXT: &str = "hub.pairing-comparison-confirm.v1";

/// The 32-byte comparison secret. Never shown, sent, or logged.
#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct PairingComparisonSecret([u8; 32]);

impl PairingComparisonSecret {
    /// The four words both devices show, from the BIP39 English list.
    #[must_use]
    pub fn words(&self) -> [&'static str; PAIRING_COMPARISON_WORDS] {
        let derived = blake3::derive_key(WORDS_CONTEXT, &self.0);
        let mut value_bytes = [0_u8; 8];
        value_bytes[2..].copy_from_slice(&derived[..6]);
        let value = u64::from_be_bytes(value_bytes) >> 4;
        let list = bip39::Language::English.word_list();
        std::array::from_fn(|k| {
            let index = ((value >> (11 * (3 - k))) & 0x7ff) as usize;
            list[index]
        })
    }

    /// The role-bound confirmation tag for `transcript`.
    pub fn confirmation(
        &self,
        role: PairingConfirmationRole,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<PairingComparisonTag, CryptoError> {
        let digest = derive_pairing_transcript_digest(transcript)
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
        Ok(confirmation_tag(
            role,
            transcript.offer.session_id,
            &digest,
            &self.0,
        ))
    }

    /// Refuses a tag for another role, session, transcript, or secret.
    pub fn verify_confirmation(
        &self,
        role: PairingConfirmationRole,
        transcript: &PairingPreAuthorizationTranscript,
        tag: &PairingComparisonTag,
    ) -> Result<(), CryptoError> {
        let expected = self.confirmation(role, transcript)?;
        if blake3::Hash::from(*expected.as_bytes()) == blake3::Hash::from(*tag.as_bytes()) {
            Ok(())
        } else {
            Err(CryptoError::PairingComparisonFailed)
        }
    }
}

impl fmt::Debug for PairingComparisonSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PairingComparisonSecret([REDACTED])")
    }
}

/// The commitment to one fresh 32-byte approver nonce.
#[must_use]
pub fn pairing_comparison_commitment(
    session_id: PairingSessionId,
    transcript_digest: PairingTranscriptDigest,
    approver_nonce: PairingNonce,
) -> PairingComparisonCommitment {
    let mut input = [0_u8; 16 + 32 + 32];
    input[..16].copy_from_slice(session_id.as_bytes());
    input[16..48].copy_from_slice(transcript_digest.as_bytes());
    input[48..].copy_from_slice(approver_nonce.as_bytes());
    PairingComparisonCommitment::from_bytes(blake3::derive_key(COMMITMENT_CONTEXT, &input))
}

/// Derives the comparison secret after checking the commitment opens over both nonces.
pub fn derive_pairing_comparison(
    exporter: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    commit: &PairingComparisonCommit,
    initiator_nonce: &PairingNonce,
    approver_nonce: &PairingNonce,
) -> Result<PairingComparisonSecret, CryptoError> {
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let digest = derive_pairing_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    if commit.session_id != transcript.offer.session_id
        || commit.transcript_digest != digest
        || commit.validate_shape().is_err()
    {
        return Err(CryptoError::PairingComparisonFailed);
    }
    if all_zero(initiator_nonce.as_bytes())
        || all_zero(approver_nonce.as_bytes())
        || initiator_nonce == approver_nonce
    {
        return Err(CryptoError::PairingComparisonFailed);
    }
    if pairing_comparison_commitment(commit.session_id, commit.transcript_digest, *approver_nonce)
        != commit.commitment
    {
        return Err(CryptoError::PairingComparisonFailed);
    }
    let canonical_commit =
        encode_canonical_body(commit).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let commit_digest = blake3::derive_key(COMMIT_DIGEST_CONTEXT, &canonical_commit);
    let mut input = [0_u8; 32 + 32 + 32 + 32 + 32];
    input[..32].copy_from_slice(digest.as_bytes());
    input[32..64].copy_from_slice(exporter.as_bytes());
    input[64..96].copy_from_slice(&commit_digest);
    input[96..128].copy_from_slice(initiator_nonce.as_bytes());
    input[128..].copy_from_slice(approver_nonce.as_bytes());
    Ok(PairingComparisonSecret(blake3::derive_key(
        SECRET_CONTEXT,
        &input,
    )))
}

fn confirmation_tag(
    role: PairingConfirmationRole,
    session_id: PairingSessionId,
    digest: &PairingTranscriptDigest,
    secret: &[u8; 32],
) -> PairingComparisonTag {
    let mut input = [0_u8; 2 + 16 + 32 + 32];
    input[..2].copy_from_slice(&role.code().to_be_bytes());
    input[2..18].copy_from_slice(session_id.as_bytes());
    input[18..50].copy_from_slice(digest.as_bytes());
    input[50..].copy_from_slice(secret);
    PairingComparisonTag::from_bytes(blake3::derive_key(CONFIRM_CONTEXT, &input))
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::manifest::ManifestGovernanceProof;
    use hub_core::{
        bounded::{BoundedString, BoundedVec},
        codec::CanonicalBytes,
        governance::GovernanceRefs,
        ids::{IrohEndpointId, PairingSessionId},
        limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
        manifest::{
            ActiveDeviceEntry, DeviceManifest, ManifestIdBody, ManifestProofBytes,
            derive_manifest_id,
        },
        manifest_authority::{
            ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthoritySubject,
        },
        pairing::{
            PairingApproverChallenge, PairingDirectAddresses, PairingRelayUrls, PairingSessionOffer,
        },
        wire::{PairingMode, WireVersion},
    };

    use crate::{
        DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret, RootSigningKey,
    };

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn root() -> RootSigningKey {
        crate::AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap()
    }

    fn approver() -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap()
    }

    fn pairing_manifest_authority(
        proof: &ManifestGovernanceProof,
        approver: &DeviceKeyBundle,
        session_id: PairingSessionId,
    ) -> ManifestAuthorityCarrier {
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proof.manifest.decode().unwrap(),
            proof.governance_operations.as_slice(),
        )
        .unwrap();
        let binding = approver
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Pairing(session_id),
                signer_device_id: approver.device_id(),
                signer_device_generation: approver.generation(),
                commitment,
            })
            .unwrap();
        ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(hub_core::codec::encode_canonical_body(proof).unwrap())
                    .unwrap(),
            ),
        }
    }

    /// A real minimally valid transcript with fixed keys, so the vector freezes the actual
    /// canonical digest path.
    fn transcript() -> PairingPreAuthorizationTranscript {
        let root = root();
        let approver = approver();
        let initiator = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let approver_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            generation: 1,
            governance_heads: BoundedVec::new(vec![authorize_approver.unsigned.governance_op_id])
                .unwrap(),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                signing_public_key: approver.signing_key().public_key(),
                encryption_public_key: approver.encryption_key().public_key(),
                iroh_endpoint_id: approver_endpoint_id,
            }])
            .unwrap(),
        };
        let manifest_id = derive_manifest_id(&id_body).unwrap();
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: CanonicalBytes::from_value(&DeviceManifest {
                version: WireVersion::new(),
                manifest_id,
                id_body,
            })
            .unwrap(),
            governance_operations: BoundedVec::new(vec![authorize_approver]).unwrap(),
            checkpoint: None,
        };
        let session_id = PairingSessionId::from_bytes([40; 16]);
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: IrohEndpointId::from_bytes([41; 32]),
            initiator_device_id: initiator.device_id(),
            proposed_device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(vec![
                BoundedString::<RELAY_URL_BYTES>::new("https://relay.example/".into()).unwrap(),
            ])
            .unwrap(),
            initiator_nonce: PairingNonce::from_bytes([42; 32]),
        };
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: root.account_id(),
            approver_endpoint_id,
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: manifest_id,
            approver_encryption_public_key: approver.encryption_key().public_key(),
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([43; 32]),
            manifest_authority: pairing_manifest_authority(&proof, &approver, session_id),
            ext: Default::default(),
        };
        PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer,
            challenge,
        }
    }

    fn invitation_transcript() -> PairingPreAuthorizationTranscript {
        let mut transcript = transcript();
        transcript.offer.mode = PairingMode::INVITATION;
        transcript.challenge.mode = PairingMode::INVITATION;
        transcript
    }

    fn comparison_commit(
        transcript: &PairingPreAuthorizationTranscript,
        approver_nonce: PairingNonce,
    ) -> PairingComparisonCommit {
        PairingComparisonCommit {
            version: WireVersion::new(),
            session_id: transcript.offer.session_id,
            transcript_digest: derive_pairing_transcript_digest(transcript).unwrap(),
            commitment: pairing_comparison_commitment(
                transcript.offer.session_id,
                derive_pairing_transcript_digest(transcript).unwrap(),
                approver_nonce,
            ),
            approver_profile: None,
            ext: Default::default(),
        }
    }

    fn secret(
        transcript: &PairingPreAuthorizationTranscript,
        exporter: &PairingExporterSecret,
        commit: &PairingComparisonCommit,
        initiator_nonce: PairingNonce,
        approver_nonce: PairingNonce,
    ) -> PairingComparisonSecret {
        derive_pairing_comparison(
            exporter,
            transcript,
            commit,
            &initiator_nonce,
            &approver_nonce,
        )
        .unwrap()
    }

    fn vector(
        transcript: &PairingPreAuthorizationTranscript,
    ) -> (
        PairingExporterSecret,
        PairingComparisonCommit,
        PairingNonce,
        PairingNonce,
    ) {
        let exporter = PairingExporterSecret::try_from_bytes([0x11; 32]).unwrap();
        let approver_nonce = PairingNonce::from_bytes([0x33; 32]);
        let initiator_nonce = PairingNonce::from_bytes([0x22; 32]);
        (
            exporter,
            comparison_commit(transcript, approver_nonce),
            initiator_nonce,
            approver_nonce,
        )
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn comparison_vector_is_frozen() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let secret = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        );
        assert_eq!(
            hex(derive_pairing_transcript_digest(&transcript)
                .unwrap()
                .as_bytes()),
            "f0c502a20295d8ccde8d2a9a3a503d2fec0e2bb7fdfa2041f9b48fb708a59e76"
        );
        assert_eq!(
            hex(hub_core::codec::encode_canonical_body(&commit)
                .unwrap()
                .as_slice()),
            "0128282828282828282828282828282828f0c502a20295d8ccde8d2a9a3a503d2fec0e2bb7fdfa2041f9b48fb708a59e764ac87d5f7e0e75532bd41cb6d593cbf8684d5921ef28e565efd96a274d091e9900"
        );
        assert_eq!(
            hex(&secret.0),
            "f8af29487044cd085f3b34beac1cb6137c1181192b4011aacb683b88efe96795"
        );
        assert_eq!(secret.words(), ["merge", "live", "lumber", "hard"]);
        assert_eq!(
            hex(secret
                .confirmation(PairingConfirmationRole::APPROVER, &transcript)
                .unwrap()
                .as_bytes()),
            "1ca314c70fd5a026e0960d55d2f91fb5c97783a706a772588b83bf42d9c9a26e"
        );
        assert_eq!(
            hex(secret
                .confirmation(PairingConfirmationRole::INITIATOR, &transcript)
                .unwrap()
                .as_bytes()),
            "961f676d67be79df874581cf949acb01bd87db2e86fb106f19ac33e95788d8b9"
        );
    }

    #[test]
    fn comparison_words_change_with_the_pairing_mode() {
        let forward = transcript();
        let invitation = invitation_transcript();
        let (exporter, _, initiator_nonce, approver_nonce) = vector(&forward);
        let forward_commit = comparison_commit(&forward, approver_nonce);
        let invitation_commit = comparison_commit(&invitation, approver_nonce);
        let forward_secret = secret(
            &forward,
            &exporter,
            &forward_commit,
            initiator_nonce,
            approver_nonce,
        );
        let invitation_secret = secret(
            &invitation,
            &exporter,
            &invitation_commit,
            initiator_nonce,
            approver_nonce,
        );
        assert_ne!(forward_secret.words(), invitation_secret.words());
        assert_ne!(
            derive_pairing_transcript_digest(&forward).unwrap(),
            derive_pairing_transcript_digest(&invitation).unwrap()
        );
    }

    #[test]
    fn confirmation_does_not_open_across_pairing_modes() {
        let forward = transcript();
        let invitation = invitation_transcript();
        let (exporter, _, initiator_nonce, approver_nonce) = vector(&forward);
        let forward_secret = secret(
            &forward,
            &exporter,
            &comparison_commit(&forward, approver_nonce),
            initiator_nonce,
            approver_nonce,
        );
        let invitation_secret = secret(
            &invitation,
            &exporter,
            &comparison_commit(&invitation, approver_nonce),
            initiator_nonce,
            approver_nonce,
        );
        let forward_tag = forward_secret
            .confirmation(PairingConfirmationRole::APPROVER, &forward)
            .unwrap();
        assert_eq!(
            invitation_secret.verify_confirmation(
                PairingConfirmationRole::APPROVER,
                &invitation,
                &forward_tag
            ),
            Err(CryptoError::PairingComparisonFailed)
        );
        let invitation_tag = invitation_secret
            .confirmation(PairingConfirmationRole::APPROVER, &invitation)
            .unwrap();
        assert_eq!(
            forward_secret.verify_confirmation(
                PairingConfirmationRole::APPROVER,
                &forward,
                &invitation_tag
            ),
            Err(CryptoError::PairingComparisonFailed)
        );
    }

    #[test]
    #[ignore = "manual frozen invitation-comparison vector regeneration"]
    fn print_invitation_comparison_vector() {
        let transcript = invitation_transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let secret = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        );
        println!(
            "T={}",
            hex(derive_pairing_transcript_digest(&transcript)
                .unwrap()
                .as_bytes())
        );
        println!(
            "commit={}",
            hex(hub_core::codec::encode_canonical_body(&commit)
                .unwrap()
                .as_slice())
        );
        println!("S={}", hex(&secret.0));
        println!("words={:?}", secret.words());
        println!(
            "approver={}",
            hex(secret
                .confirmation(PairingConfirmationRole::APPROVER, &transcript)
                .unwrap()
                .as_bytes())
        );
        println!(
            "initiator={}",
            hex(secret
                .confirmation(PairingConfirmationRole::INITIATOR, &transcript)
                .unwrap()
                .as_bytes())
        );
    }

    #[test]
    fn comparison_vector_for_an_invitation_transcript_is_frozen() {
        let transcript = invitation_transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let secret = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        );
        assert_eq!(
            hex(derive_pairing_transcript_digest(&transcript)
                .unwrap()
                .as_bytes()),
            "e49ae0ab4cf737f5a9f393d7585a0cb26940d075dcb839527ffdc5075573cfcd"
        );
        assert_eq!(
            hex(hub_core::codec::encode_canonical_body(&commit)
                .unwrap()
                .as_slice()),
            "0128282828282828282828282828282828e49ae0ab4cf737f5a9f393d7585a0cb26940d075dcb839527ffdc5075573cfcdc85740ad00f140c0cbed946e0462a4e32e1af3cdd88ccf331080b8b51803d7f500"
        );
        assert_eq!(
            hex(&secret.0),
            "cddcb6cb2107fba789868efe6d7a0168166e3c48730407a321f137b8f608bbd2"
        );
        assert_eq!(secret.words(), ["prevent", "school", "pistol", "galaxy"]);
        assert_eq!(
            hex(secret
                .confirmation(PairingConfirmationRole::APPROVER, &transcript)
                .unwrap()
                .as_bytes()),
            "18a421fe28dfe19911c4fb3dd1fa8006cde0dad15c2499aa47261f8bcab9a354"
        );
        assert_eq!(
            hex(secret
                .confirmation(PairingConfirmationRole::INITIATOR, &transcript)
                .unwrap()
                .as_bytes()),
            "4547f5298ec543ba8eb18ae4acec987c912fd6566af0f33cee29757231a9042b"
        );
    }

    #[test]
    fn comparison_words_change_with_transcript_exporter_commit_or_either_nonce() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let base = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        );
        let other_exporter = PairingExporterSecret::try_from_bytes([0x12; 32]).unwrap();
        assert_ne!(
            base.words(),
            secret(
                &transcript,
                &other_exporter,
                &commit,
                initiator_nonce,
                approver_nonce
            )
            .words()
        );

        let mut other_commit = commit.clone();
        other_commit.commitment = pairing_comparison_commitment(
            commit.session_id,
            commit.transcript_digest,
            PairingNonce::from_bytes([0x34; 32]),
        );
        assert_ne!(
            base.words(),
            secret(
                &transcript,
                &exporter,
                &other_commit,
                initiator_nonce,
                PairingNonce::from_bytes([0x34; 32])
            )
            .words()
        );
        assert_ne!(
            base.words(),
            secret(
                &transcript,
                &exporter,
                &commit,
                PairingNonce::from_bytes([0x23; 32]),
                approver_nonce
            )
            .words()
        );

        let mut other_transcript = transcript.clone();
        other_transcript.offer.initiator_nonce = PairingNonce::from_bytes([0x44; 32]);
        let other_approver_nonce = PairingNonce::from_bytes([0x33; 32]);
        assert_ne!(
            base.words(),
            secret(
                &other_transcript,
                &exporter,
                &comparison_commit(&other_transcript, other_approver_nonce),
                initiator_nonce,
                other_approver_nonce
            )
            .words()
        );
    }

    #[test]
    fn comparison_refuses_a_reveal_that_does_not_open_the_commitment() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, _) = vector(&transcript);
        assert_eq!(
            derive_pairing_comparison(
                &exporter,
                &transcript,
                &commit,
                &initiator_nonce,
                &PairingNonce::from_bytes([0x34; 32]),
            ),
            Err(CryptoError::PairingComparisonFailed)
        );
    }

    #[test]
    fn comparison_refuses_zero_or_equal_nonces() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        assert_eq!(
            derive_pairing_comparison(
                &exporter,
                &transcript,
                &commit,
                &PairingNonce::from_bytes([0; 32]),
                &approver_nonce,
            ),
            Err(CryptoError::PairingComparisonFailed)
        );
        assert_eq!(
            derive_pairing_comparison(
                &exporter,
                &transcript,
                &commit,
                &initiator_nonce,
                &PairingNonce::from_bytes([0; 32]),
            ),
            Err(CryptoError::PairingComparisonFailed)
        );
        assert_eq!(
            derive_pairing_comparison(
                &exporter,
                &transcript,
                &commit,
                &initiator_nonce,
                &initiator_nonce,
            ),
            Err(CryptoError::PairingComparisonFailed)
        );
    }

    #[test]
    fn comparison_tags_are_role_separated_and_do_not_reflect() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let secret = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        );
        let approver = secret
            .confirmation(PairingConfirmationRole::APPROVER, &transcript)
            .unwrap();
        let initiator = secret
            .confirmation(PairingConfirmationRole::INITIATOR, &transcript)
            .unwrap();
        assert_ne!(approver, initiator);
        assert!(
            secret
                .verify_confirmation(PairingConfirmationRole::APPROVER, &transcript, &approver)
                .is_ok()
        );
        assert_eq!(
            secret.verify_confirmation(PairingConfirmationRole::INITIATOR, &transcript, &approver),
            Err(CryptoError::PairingComparisonFailed)
        );
    }

    #[test]
    fn comparison_decoys_are_three_distinct_words_outside_the_real_four() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let words = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        )
        .words();
        let mut entropy = PatternEntropy(7);
        for _ in 0..32 {
            let decoys = pairing_comparison_decoys(&words, &mut entropy).unwrap();
            assert_eq!(decoys.len(), 3);
            for (index, decoy) in decoys.iter().enumerate() {
                assert!(!words.contains(decoy), "a decoy must not be a real word");
                assert!(
                    !decoys[..index].contains(decoy),
                    "the three decoys must be distinct"
                );
                assert!(pairing_comparison_word_list().contains(decoy));
            }
        }
    }

    #[test]
    fn comparison_words_are_four_bip39_english_words_from_44_bits() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let words = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        )
        .words();
        assert_eq!(words.len(), PAIRING_COMPARISON_WORDS);
        for word in words {
            assert!(bip39::Language::English.word_list().contains(&word));
        }
    }

    /// HUNT-pairing-2: the four words are four independent 11-bit draws, so about one pairing
    /// in 340 shows a repeated word. The reverse-pairing word picker (`ApproverWordPick` in
    /// `apps/desktop/src/features/devices/PairingFlow.tsx`) keeps a set of picked words, so it
    /// can never select a repeated word twice and "They match" never turns on.
    #[test]
    #[ignore = "HUNT-pairing-2: comparison words can repeat, which the reverse word picker cannot match"]
    fn hunt_pairing_2_comparison_words_never_repeat_a_word() {
        let mut repeated = None;
        for seed in 0_u32..4_096 {
            let mut bytes = [0_u8; 32];
            bytes[..4].copy_from_slice(&seed.to_be_bytes());
            let words = PairingComparisonSecret(bytes).words();
            let distinct = words
                .iter()
                .enumerate()
                .all(|(index, word)| !words[..index].contains(word));
            if !distinct {
                repeated = Some((seed, words));
                break;
            }
        }
        assert_eq!(
            repeated, None,
            "a comparison secret produced a repeated word"
        );
    }

    #[test]
    fn comparison_secret_debug_is_redacted() {
        let transcript = transcript();
        let (exporter, commit, initiator_nonce, approver_nonce) = vector(&transcript);
        let secret = secret(
            &transcript,
            &exporter,
            &commit,
            initiator_nonce,
            approver_nonce,
        );
        assert_eq!(format!("{secret:?}"), "PairingComparisonSecret([REDACTED])");
    }
}

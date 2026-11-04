//! Typed signatures over nested command proofs. No I/O. I04/I16: the exact
//! outer command and both extension regions survive child-signature omission.

use hub_core::codec::CanonicalBytes;
use hub_core::mailbox::grants::AuthorityReadGrant;
use hub_core::mailbox::ids::GrantId;
use hub_core::mailbox::requests::Describe;
use hub_core::mailbox::requests::RecordGet;
use hub_core::wire::Ed25519PublicKey;

use super::{MailboxSigningKey, verify_command, verify_signup};
use crate::CryptoError;

impl MailboxSigningKey {
    /// Signs signup with the exact recovery key named by its nested request.
    pub fn sign_signup_describe(
        &self,
        mut request: Describe,
        exporter: &[u8; 32],
        request_id: &[u8; 16],
    ) -> Result<Describe, CryptoError> {
        crate::canonical::understood_body(&request)?;
        let mut signup = request
            .signup
            .as_ref()
            .ok_or(CryptoError::InvalidProtocolBody)?
            .decode()
            .map_err(crate::canonical::error)?;
        if signup.recovery_key != self.public_key().into_bytes() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        signup.signature = self.sign_signup(
            exporter,
            request_id,
            &request
                .signup_unsigned_bytes()
                .map_err(crate::canonical::error)?,
        )?;
        request.signup =
            Some(CanonicalBytes::from_value(&signup).map_err(crate::canonical::error)?);
        Ok(request)
    }

    /// Signs kind-2 reads with the exact ID from a validated authority route.
    /// The caller must first verify the root-signed authority-access hash.
    pub fn sign_record_get(
        &self,
        expected_grant: GrantId,
        mut request: RecordGet,
        exporter: &[u8; 32],
        request_id: &[u8; 16],
    ) -> Result<RecordGet, CryptoError> {
        crate::canonical::understood_body(&request)?;
        if request.kind != hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let mut proof = request
            .read_proof
            .as_ref()
            .ok_or(CryptoError::InvalidProtocolBody)?
            .decode()
            .map_err(crate::canonical::error)?;
        if proof.grant_id != expected_grant {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        proof.signature = self.sign_command(
            exporter,
            request_id,
            hub_core::mailbox::ops::FrameKind::RECORD_GET.code(),
            &request
                .read_unsigned_bytes()
                .map_err(crate::canonical::error)?,
        )?;
        request.read_proof =
            Some(CanonicalBytes::from_value(&proof).map_err(crate::canonical::error)?);
        Ok(request)
    }
}

/// Checks signup recovery-key possession before admission; the durable ledger fixes prior binding.
pub fn verify_signup_describe(
    request: &Describe,
    exporter: &[u8; 32],
    request_id: &[u8; 16],
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(request)?;
    let signup = request
        .signup
        .as_ref()
        .ok_or(CryptoError::InvalidProtocolBody)?
        .decode()
        .map_err(crate::canonical::error)?;
    verify_signup(
        Ed25519PublicKey::from_bytes(signup.recovery_key),
        exporter,
        request_id,
        &request
            .signup_unsigned_bytes()
            .map_err(crate::canonical::error)?,
        signup.signature,
    )
}

/// Verifies a kind-2 record read against an active grant selected from the exact current ledger.
/// Revoked or unknown grant states grant no rights, and recovery records are never exposed.
pub fn verify_record_get(
    grant: &AuthorityReadGrant,
    request: &RecordGet,
    exporter: &[u8; 32],
    request_id: &[u8; 16],
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(grant)?;
    crate::canonical::understood_body(request)?;
    if grant.state != hub_core::mailbox::grants::GrantState::ACTIVE
        || request.kind != hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let proof = request
        .read_proof
        .as_ref()
        .ok_or(CryptoError::InvalidProtocolBody)?
        .decode()
        .map_err(crate::canonical::error)?;
    if proof.grant_id != grant.id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_command(
        Ed25519PublicKey::from_bytes(grant.read_key),
        exporter,
        request_id,
        hub_core::mailbox::ops::FrameKind::RECORD_GET.code(),
        &request
            .read_unsigned_bytes()
            .map_err(crate::canonical::error)?,
        proof.signature,
    )
}

#[cfg(test)]
mod tests {
    //! Nested proofs bind complete parent/child bytes, roles and active grant state.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hub_core::{
        mailbox::{ids::AllocationId, provisioning::SignupRequest, requests::RecordReadProof},
        wire::Ed25519Signature,
    };
    use zeroize::Zeroizing;

    fn assert_golden(name: &str, body: &[u8], message: &[u8], signature: Ed25519Signature) {
        let row = include_str!("../../vectors/nested_proof_goldens.tsv")
            .lines()
            .find(|line| line.split('\t').next() == Some(name))
            .unwrap();
        let expected = format!(
            "{}\t{}\t{}\t{}",
            name,
            data_encoding::HEXLOWER.encode(body),
            data_encoding::HEXLOWER.encode(message),
            data_encoding::HEXLOWER.encode(signature.as_bytes()),
        );
        assert_eq!(row, expected);
    }

    #[test]
    fn signup_binds_both_regions_and_is_distinct_from_command_proof() {
        let key = MailboxSigningKey::from_seed(Zeroizing::new([1; 32]));
        let signup = SignupRequest {
            allocation: AllocationId::from_bytes([2; 32]),
            recovery_key: key.public_key().into_bytes(),
            recovery_encryption_key: [3; 32],
            requested_plan: None,
            work: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: postcard::from_bytes(&[3, 4, 1, 9]).unwrap(),
        };
        let request = Describe {
            signup: Some(CanonicalBytes::from_value(&signup).unwrap()),
            ext: postcard::from_bytes(&[3, 4, 1, 8]).unwrap(),
        };
        let signed = key
            .sign_signup_describe(request, &[4; 32], &[5; 16])
            .unwrap();
        verify_signup_describe(&signed, &[4; 32], &[5; 16]).unwrap();
        let child = signed.signup.as_ref().unwrap().decode().unwrap();
        let unsigned = signed.signup_unsigned_bytes().unwrap();
        assert_eq!(
            hub_core::codec::encode_canonical_body(&signed)
                .unwrap()
                .len()
                - unsigned.len(),
            65
        );
        let message = crate::mailbox::tx(
            "hub.mailbox.signup.v1",
            &[
                &[4; 32],
                &[5; 16],
                &crate::mailbox::scalar(hub_core::mailbox::ops::FrameKind::DESCRIBE.code())
                    .unwrap(),
                &unsigned,
            ],
        )
        .unwrap();
        assert_golden("signup", &unsigned, &message, child.signature);
        assert!(
            verify_command(
                key.public_key(),
                &[4; 32],
                &[5; 16],
                hub_core::mailbox::ops::FrameKind::DESCRIBE.code(),
                &signed.signup_unsigned_bytes().unwrap(),
                child.signature
            )
            .is_err()
        );
        let mut edited = signed.clone();
        edited.ext = Default::default();
        assert!(verify_signup_describe(&edited, &[4; 32], &[5; 16]).is_err());
        let mut child = child;
        child.ext = Default::default();
        edited = signed;
        edited.signup = Some(CanonicalBytes::from_value(&child).unwrap());
        assert!(verify_signup_describe(&edited, &[4; 32], &[5; 16]).is_err());
    }

    #[test]
    fn read_grant_cannot_read_recovery_or_replay_after_revocation() {
        let allocation = AllocationId::from_bytes([1; 32]);
        let key = MailboxSigningKey::from_seed(Zeroizing::new([2; 32]));
        let id = super::super::authority_read_id(allocation, key.public_key()).unwrap();
        let proof = RecordReadProof {
            grant_id: id,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: postcard::from_bytes(&[63, 2, 61].into_iter().chain([9; 61]).collect::<Vec<_>>())
                .unwrap(),
        };
        let request = RecordGet {
            kind: hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
            record_id: Some([3; 32]),
            page_index: 300,
            read_proof: Some(CanonicalBytes::from_value(&proof).unwrap()),
            ext: postcard::from_bytes(&[3, 4, 1, 8]).unwrap(),
        };
        let signed = key
            .sign_record_get(id, request, &[4; 32], &[5; 16])
            .unwrap();
        let mut grant = AuthorityReadGrant {
            id,
            read_key: key.public_key().into_bytes(),
            revision: 1,
            state: hub_core::mailbox::grants::GrantState::ACTIVE,
            ext: Default::default(),
        };
        verify_record_get(&grant, &signed, &[4; 32], &[5; 16]).unwrap();
        let unsigned = signed.read_unsigned_bytes().unwrap();
        assert_eq!(
            hub_core::codec::encode_canonical_body(&signed)
                .unwrap()
                .len()
                - unsigned.len(),
            65
        );
        let message = crate::mailbox::command_transcript(
            &[4; 32],
            &[5; 16],
            hub_core::mailbox::ops::FrameKind::RECORD_GET.code(),
            &unsigned,
        )
        .unwrap();
        let child = signed.read_proof.as_ref().unwrap().decode().unwrap();
        assert_golden("read", &unsigned, &message, child.signature);
        let mut changed = signed.clone();
        changed.page_index += 1;
        assert!(verify_record_get(&grant, &changed, &[4; 32], &[5; 16]).is_err());
        changed = signed.clone();
        changed.kind = hub_core::mailbox::records::RecordKind::RECOVERY;
        assert!(verify_record_get(&grant, &changed, &[4; 32], &[5; 16]).is_err());
        grant.state = hub_core::mailbox::grants::GrantState::REVOKED;
        assert!(verify_record_get(&grant, &signed, &[4; 32], &[5; 16]).is_err());
    }
}

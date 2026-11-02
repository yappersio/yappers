//! Typed recovery-key Auth for data-only reads of one seed-derived store allocation.
//! No slot, roster, enrollment, reset or account activation is created (I04/I21).
use super::MailboxRootSecrets;
use crate::CryptoError;
use hub_core::{
    mailbox::{
        ids::SlotId,
        ops::FrameKind,
        requests::{Auth, AuthRole},
    },
    wire::Ed25519Signature,
};

impl MailboxRootSecrets {
    /// Proves recovery-key possession on the exact TLS exporter/request identity.
    /// Auth grants only the protocol's recovery-reader role; it never selects an
    /// inbox slot or changes membership. The caller pins the service and bounds
    /// this exchange within its already admitted account recovery opportunity.
    pub fn recovery_auth(&self, exporter: &[u8; 32], id: [u8; 16]) -> Result<Auth, CryptoError> {
        let mut auth = Auth {
            role: AuthRole::RECOVERY,
            allocation: self.allocation(),
            slot: SlotId::from_bytes([0; 16]),
            activation: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        auth.signature = self.recovery_signing().sign_command(
            exporter,
            &id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(auth)
    }
}

#[cfg(test)]
mod tests {
    //! Recovery Auth stays in its defined role and binds connection, request and store.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::mailbox::verify_command;
    use hub_core::{
        codec::{decode_canonical_body, encode_canonical_body},
        mailbox::ids::StoreId,
    };

    #[test]
    fn recovery_auth_is_data_only_and_has_no_slot_or_activation() {
        let root = MailboxRootSecrets::derive(&[7; 64], StoreId::from_bytes([1; 16])).unwrap();
        let auth = root.recovery_auth(&[8; 32], [9; 16]).unwrap();
        assert_eq!(auth.role, AuthRole::RECOVERY);
        assert_eq!(auth.allocation, root.allocation());
        assert!(auth.slot.is_zero());
        assert!(auth.activation.is_none());
        let bytes = encode_canonical_body(&auth).unwrap();
        assert_eq!(bytes.len(), 114);
        // Independently derived/framed/signed by vectors/recovery_auth_oracle.py.
        assert_eq!(
            data_encoding::HEXLOWER.encode(&bytes),
            concat!(
                "000f979242780c81d912f5ec5c68de5f367104c7ee3c3a4446e1cde10e23302b1c",
                "0000000000000000000000000000000000",
                "a87d37b38c8d3547d21f66ff938095ccc7b616a63f0fe21c6162b1cd022bb26b",
                "a50e81e70a033311d4dd4ffa1c9827d47b1e6e4b615dcb839e03bf80cbd65b06",
            )
        );
        assert_eq!(
            decode_canonical_body::<Auth>(&bytes)
                .unwrap()
                .unsigned_bytes()
                .unwrap(),
            auth.unsigned_bytes().unwrap()
        );
        verify_command(
            root.recovery_signing().public_key(),
            &[8; 32],
            &[9; 16],
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().unwrap(),
            auth.signature,
        )
        .unwrap();
        assert!(root.recovery_auth(&[8; 32], [0; 16]).is_err());
    }

    #[test]
    fn recovery_auth_cannot_replay_on_another_exporter_request_kind_or_store() {
        let root = MailboxRootSecrets::derive(&[7; 64], StoreId::from_bytes([1; 16])).unwrap();
        let other = MailboxRootSecrets::derive(&[7; 64], StoreId::from_bytes([2; 16])).unwrap();
        let auth = root.recovery_auth(&[8; 32], [9; 16]).unwrap();
        for (key, exporter, id, kind) in [
            (
                root.recovery_signing().public_key(),
                [10; 32],
                [9; 16],
                FrameKind::AUTH.code(),
            ),
            (
                root.recovery_signing().public_key(),
                [8; 32],
                [10; 16],
                FrameKind::AUTH.code(),
            ),
            (
                root.recovery_signing().public_key(),
                [8; 32],
                [9; 16],
                FrameKind::PENDING.code(),
            ),
            (
                other.recovery_signing().public_key(),
                [8; 32],
                [9; 16],
                FrameKind::AUTH.code(),
            ),
        ] {
            assert!(
                verify_command(
                    key,
                    &exporter,
                    &id,
                    kind,
                    &auth.unsigned_bytes().unwrap(),
                    auth.signature
                )
                .is_err()
            );
        }
    }
}

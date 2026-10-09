//! Connection-scoped TLS-exporter MAC. Proves only membership in this live
//! connection; the App separately verifies current account/device/contact authority.
use hub_core::{
    codec::encode_canonical_body,
    dm_typing::{DmTypingNotice, DmTypingUnsigned},
};
use zeroize::Zeroizing;
pub struct DmTypingExporterSecret(Zeroizing<[u8; 32]>);
impl std::fmt::Debug for DmTypingExporterSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DmTypingExporterSecret([REDACTED])")
    }
}
#[derive(Debug, thiserror::Error)]
pub enum DmTypingProofError {
    #[error("invalid DM typing exporter or proof")]
    Invalid,
    #[error("invalid DM typing encoding")]
    Encoding,
}
impl DmTypingExporterSecret {
    pub fn from_bytes(bytes: Zeroizing<[u8; 32]>) -> Result<Self, DmTypingProofError> {
        if *bytes == [0; 32] {
            return Err(DmTypingProofError::Invalid);
        }
        Ok(Self(bytes))
    }
    fn proof(&self, unsigned: &DmTypingUnsigned) -> Result<blake3::Hash, DmTypingProofError> {
        let bytes = encode_canonical_body(unsigned).map_err(|_| DmTypingProofError::Encoding)?;
        let mut hash = Zeroizing::new(blake3::Hasher::new_keyed(&self.0));
        hash.update(b"hub.dm-typing-notice-mac.v1");
        hash.update(&bytes);
        Ok(hash.finalize())
    }
    pub fn seal(
        &self,
        device: &crate::DeviceKeyBundle,
        unsigned: DmTypingUnsigned,
    ) -> Result<DmTypingNotice, DmTypingProofError> {
        if unsigned.from_device != device.device_id()
            || unsigned.device_generation != device.generation()
        {
            return Err(DmTypingProofError::Invalid);
        }
        let connection_proof = *self.proof(&unsigned)?.as_bytes();
        device
            .sign_dm_typing_notice(connection_proof, unsigned)
            .map_err(|_| DmTypingProofError::Invalid)
    }
    pub fn verify(&self, notice: &DmTypingNotice) -> Result<(), DmTypingProofError> {
        if self.proof(&notice.unsigned)? == blake3::Hash::from_bytes(notice.connection_proof) {
            Ok(())
        } else {
            Err(DmTypingProofError::Invalid)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        ids::{AccountId, DeviceId},
        wire::WireVersion,
    };
    struct Entropy(u8);
    impl crate::EntropySource for Entropy {
        fn fill(&mut self, out: &mut [u8]) -> Result<(), crate::EntropyError> {
            out.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
    #[test]
    fn exporter_proof_rejects_another_connection_sequence_actor_and_destination() {
        let one = DmTypingExporterSecret::from_bytes(Zeroizing::new([1; 32])).unwrap();
        let two = DmTypingExporterSecret::from_bytes(Zeroizing::new([2; 32])).unwrap();
        let device = crate::DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
        let unsigned = DmTypingUnsigned {
            version: WireVersion::new(),
            from_account: AccountId::from_bytes([1; 32]),
            to_account: AccountId::from_bytes([2; 32]),
            from_device: device.device_id(),
            device_generation: 1,
            sequence: 1,
            active: true,
            ext: Default::default(),
        };
        let notice = one.seal(&device, unsigned).unwrap();
        one.verify(&notice).unwrap();
        verify_dm_typing_signature(&notice, device.signing_key().public_key()).unwrap();
        let other = crate::DeviceKeyBundle::generate(1, &mut Entropy(30)).unwrap();
        assert!(verify_dm_typing_signature(&notice, other.signing_key().public_key()).is_err());
        assert!(two.verify(&notice).is_err());
        for field in 0..4 {
            let mut changed = notice.clone();
            match field {
                0 => changed.unsigned.sequence += 1,
                1 => changed.unsigned.from_device = DeviceId::from_bytes([4; 32]),
                2 => changed.unsigned.to_account = AccountId::from_bytes([4; 32]),
                _ => changed.unsigned.active = false,
            }
            assert!(one.verify(&changed).is_err());
        }
    }
}

fn signable(
    unsigned: &DmTypingUnsigned,
    proof: &[u8; 32],
) -> hub_core::dm_typing::DmTypingSignable {
    hub_core::dm_typing::DmTypingSignable {
        connection_proof: *proof,
        unsigned: unsigned.clone(),
    }
}
pub(crate) fn sign_notice(
    key: &crate::provider::SigningSecret,
    unsigned: DmTypingUnsigned,
    connection_proof: [u8; 32],
) -> Result<DmTypingNotice, crate::CryptoError> {
    let device_signature = crate::signing::sign_canonical(
        key,
        hub_core::domains::SignatureDomain::DmTypingNotice,
        &signable(&unsigned, &connection_proof),
    )?;
    Ok(DmTypingNotice {
        connection_proof,
        device_signature,
        unsigned,
    })
}
pub fn verify_dm_typing_signature(
    notice: &DmTypingNotice,
    key: hub_core::wire::Ed25519PublicKey,
) -> Result<(), DmTypingProofError> {
    crate::signing::verify_canonical(
        key,
        hub_core::domains::SignatureDomain::DmTypingNotice,
        &signable(&notice.unsigned, &notice.connection_proof),
        notice.device_signature,
    )
    .map_err(|_| DmTypingProofError::Invalid)
}

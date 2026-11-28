//! Connection-scoped TLS-exporter MAC for an ephemeral DM poke. Proves only
//! membership in this live connection; the App separately verifies current
//! account, device and contact authority.
use hub_core::{
    codec::encode_canonical_body,
    dm_poke::{DmPokeNotice, DmPokeUnsigned},
};
use zeroize::Zeroizing;

pub struct DmPokeExporterSecret(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for DmPokeExporterSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DmPokeExporterSecret([REDACTED])")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DmPokeProofError {
    #[error("invalid DM poke exporter or proof")]
    Invalid,
    #[error("invalid DM poke encoding")]
    Encoding,
}

impl DmPokeExporterSecret {
    pub fn from_bytes(bytes: Zeroizing<[u8; 32]>) -> Result<Self, DmPokeProofError> {
        if *bytes == [0; 32] {
            return Err(DmPokeProofError::Invalid);
        }
        Ok(Self(bytes))
    }

    fn proof(&self, unsigned: &DmPokeUnsigned) -> Result<blake3::Hash, DmPokeProofError> {
        let bytes = encode_canonical_body(unsigned).map_err(|_| DmPokeProofError::Encoding)?;
        let mut hash = Zeroizing::new(blake3::Hasher::new_keyed(&self.0));
        hash.update(b"hub.dm-poke-notice-mac.v1");
        hash.update(&bytes);
        Ok(hash.finalize())
    }

    pub fn seal(
        &self,
        device: &crate::DeviceKeyBundle,
        unsigned: DmPokeUnsigned,
    ) -> Result<DmPokeNotice, DmPokeProofError> {
        if unsigned.from_device != device.device_id()
            || unsigned.device_generation != device.generation()
        {
            return Err(DmPokeProofError::Invalid);
        }
        let connection_proof = *self.proof(&unsigned)?.as_bytes();
        Ok(DmPokeNotice {
            connection_proof,
            unsigned,
        })
    }

    pub fn verify(&self, notice: &DmPokeNotice) -> Result<(), DmPokeProofError> {
        if self.proof(&notice.unsigned)? == blake3::Hash::from_bytes(notice.connection_proof) {
            Ok(())
        } else {
            Err(DmPokeProofError::Invalid)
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
        let one = DmPokeExporterSecret::from_bytes(Zeroizing::new([1; 32])).unwrap();
        let two = DmPokeExporterSecret::from_bytes(Zeroizing::new([2; 32])).unwrap();
        let device = crate::DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
        let unsigned = DmPokeUnsigned {
            version: WireVersion::new(),
            from_account: AccountId::from_bytes([1; 32]),
            to_account: AccountId::from_bytes([2; 32]),
            from_device: device.device_id(),
            device_generation: 1,
            sequence: 1,
            at_ms: 1_700_000_000_000,
            ext: Default::default(),
        };
        let notice = one.seal(&device, unsigned).unwrap();
        one.verify(&notice).unwrap();
        let other = crate::DeviceKeyBundle::generate(1, &mut Entropy(30)).unwrap();
        assert!(one.seal(&other, notice.unsigned.clone()).is_err());
        assert!(two.verify(&notice).is_err());
        for field in 0..4 {
            let mut changed = notice.clone();
            match field {
                0 => changed.unsigned.sequence += 1,
                1 => changed.unsigned.from_device = DeviceId::from_bytes([4; 32]),
                2 => changed.unsigned.to_account = AccountId::from_bytes([4; 32]),
                _ => changed.unsigned.at_ms += 1,
            }
            assert!(one.verify(&changed).is_err());
        }
    }
}

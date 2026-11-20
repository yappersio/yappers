//! A DM realtime frame's connection-scoped TLS-exporter MAC (note 33,
//! section 3). Proves only that the frame came over this live connection from
//! the device at its other end; the App separately checks that device's
//! current authority, the contact and the instance.
use hub_core::{
    codec::encode_canonical_body,
    webxdc_realtime::{DmAppRealtimeFrame, DmAppRealtimeUnsigned},
};
use zeroize::Zeroizing;

/// The exporter secret of one live friend-packet connection, under
/// [`hub_core::webxdc_realtime::DM_APP_REALTIME_EXPORTER_LABEL`].
pub struct DmAppRealtimeExporterSecret(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for DmAppRealtimeExporterSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DmAppRealtimeExporterSecret([REDACTED])")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DmAppRealtimeProofError {
    #[error("invalid DM realtime exporter or proof")]
    Invalid,
    #[error("invalid DM realtime encoding")]
    Encoding,
}

impl DmAppRealtimeExporterSecret {
    pub fn from_bytes(bytes: Zeroizing<[u8; 32]>) -> Result<Self, DmAppRealtimeProofError> {
        if *bytes == [0; 32] {
            return Err(DmAppRealtimeProofError::Invalid);
        }
        Ok(Self(bytes))
    }

    fn proof(
        &self,
        unsigned: &DmAppRealtimeUnsigned,
    ) -> Result<blake3::Hash, DmAppRealtimeProofError> {
        let bytes =
            encode_canonical_body(unsigned).map_err(|_| DmAppRealtimeProofError::Encoding)?;
        let mut hash = Zeroizing::new(blake3::Hasher::new_keyed(&self.0));
        hash.update(b"hub.dm-app-realtime-frame-mac.v1");
        hash.update(&bytes);
        Ok(hash.finalize())
    }

    /// Seals `unsigned` for this connection. It must name `device` as its
    /// sender.
    pub fn seal(
        &self,
        device: &crate::DeviceKeyBundle,
        unsigned: DmAppRealtimeUnsigned,
    ) -> Result<DmAppRealtimeFrame, DmAppRealtimeProofError> {
        if unsigned.from_device != device.device_id()
            || unsigned.device_generation != device.generation()
        {
            return Err(DmAppRealtimeProofError::Invalid);
        }
        let connection_proof = *self.proof(&unsigned)?.as_bytes();
        Ok(DmAppRealtimeFrame {
            connection_proof,
            unsigned,
        })
    }

    /// Whether `frame`'s proof was made for this connection over exactly its
    /// body.
    pub fn verify(&self, frame: &DmAppRealtimeFrame) -> Result<(), DmAppRealtimeProofError> {
        if self.proof(&frame.unsigned)? == blake3::Hash::from_bytes(frame.connection_proof) {
            Ok(())
        } else {
            Err(DmAppRealtimeProofError::Invalid)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedBytes,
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
    fn the_proof_refuses_another_connection_instance_payload_or_sender() {
        let one = DmAppRealtimeExporterSecret::from_bytes(Zeroizing::new([1; 32])).unwrap();
        let two = DmAppRealtimeExporterSecret::from_bytes(Zeroizing::new([2; 32])).unwrap();
        let device = crate::DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
        let unsigned = DmAppRealtimeUnsigned {
            version: WireVersion::new(),
            from_account: AccountId::from_bytes([1; 32]),
            to_account: AccountId::from_bytes([2; 32]),
            from_device: device.device_id(),
            device_generation: 1,
            instance: [5; 16],
            sequence: 1,
            payload: BoundedBytes::new(b"move e4".to_vec()).unwrap(),
            ext: Default::default(),
        };
        let frame = one.seal(&device, unsigned).unwrap();
        one.verify(&frame).unwrap();
        let other = crate::DeviceKeyBundle::generate(1, &mut Entropy(30)).unwrap();
        assert!(one.seal(&other, frame.unsigned.clone()).is_err());
        assert!(two.verify(&frame).is_err());
        for field in 0..5 {
            let mut changed = frame.clone();
            match field {
                0 => changed.unsigned.sequence += 1,
                1 => changed.unsigned.from_device = DeviceId::from_bytes([4; 32]),
                2 => changed.unsigned.to_account = AccountId::from_bytes([4; 32]),
                3 => changed.unsigned.instance = [6; 16],
                _ => changed.unsigned.payload = BoundedBytes::new(b"move e5".to_vec()).unwrap(),
            }
            assert!(one.verify(&changed).is_err());
        }
    }
}

use hub_crypto::{CryptoError, DeviceKeyBundle, EntropyError, EntropySource};

struct PatternEntropy {
    call: u8,
    fail_on_call: Option<u8>,
}

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.call += 1;
        if self.fail_on_call == Some(self.call) {
            return Err(EntropyError::Unavailable);
        }
        destination.fill(self.call);
        Ok(())
    }
}

#[test]
fn device_material_is_independent_and_deterministic_under_injected_entropy() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let keys = DeviceKeyBundle::generate(7, &mut entropy).unwrap();

    assert_eq!(keys.generation(), 7);
    assert_eq!(keys.device_id().as_bytes(), &[1_u8; 32]);
    assert_ne!(
        keys.signing_key().public_key().as_bytes(),
        keys.encryption_key().public_key().as_bytes()
    );
    assert_eq!(
        keys.encryption_key().key_id(),
        hub_core::wire::derive_encryption_key_id(&keys.encryption_key().public_key())
    );
}

#[test]
fn invalid_generation_consumes_no_entropy() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    assert_eq!(
        DeviceKeyBundle::generate(0, &mut entropy).unwrap_err(),
        CryptoError::InvalidDeviceGeneration
    );
    assert_eq!(entropy.call, 0);
}

#[test]
fn every_entropy_failure_point_propagates() {
    for fail_on_call in 1..=3 {
        let mut entropy = PatternEntropy {
            call: 0,
            fail_on_call: Some(fail_on_call),
        };
        assert_eq!(
            DeviceKeyBundle::generate(1, &mut entropy).unwrap_err(),
            CryptoError::EntropyUnavailable
        );
    }
}

#[test]
fn device_debug_does_not_expose_injected_secret_patterns() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let keys = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let debug = format!("{keys:?}");

    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("[2, 2, 2"));
    assert!(!debug.contains("[3, 3, 3"));
}

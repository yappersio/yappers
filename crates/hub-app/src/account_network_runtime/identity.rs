//! Pure current-device and card-signer selection for account reconciliation.
//! Membership/generation, both keys and the endpoint must match the running device.
use hub_core::{
    ids::{DeviceId, IrohEndpointId},
    manifest::ActiveDeviceEntry,
};
use hub_crypto::DeviceKeyBundle;

/// Requires the exact local generation, both current keys and bound endpoint.
pub(super) fn carries_local_device(
    entries: &[ActiveDeviceEntry],
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
) -> bool {
    entries.iter().any(|entry| {
        entry.device_id == device.device_id()
            && entry.device_generation == device.generation()
            && entry.signing_public_key == device.signing_key().public_key()
            && entry.encryption_public_key == device.encryption_key().public_key()
            && entry.iroh_endpoint_id == endpoint
    })
}

/// Selects a compact card's exact signer independently of manifest order.
pub(super) fn card_signer_entry(
    entries: &[hub_core::manifest::ActiveDeviceEntry],
    signer_device_id: DeviceId,
    signer_device_generation: u32,
) -> Option<&hub_core::manifest::ActiveDeviceEntry> {
    entries.iter().find(|entry| {
        entry.device_id == signer_device_id && entry.device_generation == signer_device_generation
    })
}

#[cfg(test)]
mod card_signer_entry_tests {
    use hub_core::{ids::IrohEndpointId, manifest::ActiveDeviceEntry};
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

    use super::{card_signer_entry, carries_local_device};

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            destination.fill(self.0);
            Ok(())
        }
    }

    fn entry(device: &DeviceKeyBundle, endpoint_marker: u8) -> ActiveDeviceEntry {
        ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
        }
    }

    #[test]
    fn card_signer_selects_exact_device_independent_of_manifest_order() {
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let first_entry = entry(&first, 30);
        let second_entry = entry(&second, 40);

        let second_order = [first_entry.clone(), second_entry.clone()];
        let second_selected =
            card_signer_entry(&second_order, second.device_id(), second.generation()).unwrap();
        assert_eq!(second_selected, &second_entry);

        let first_order = [second_entry, first_entry.clone()];
        let first_selected =
            card_signer_entry(&first_order, first.device_id(), first.generation()).unwrap();
        assert_eq!(first_selected, &first_entry);
    }

    #[test]
    fn card_signer_rejects_missing_device_or_generation() {
        let present = DeviceKeyBundle::generate(1, &mut PatternEntropy(50)).unwrap();
        let missing = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
        let entries = [entry(&present, 70)];

        assert!(card_signer_entry(&entries, missing.device_id(), missing.generation()).is_none());
        assert!(card_signer_entry(&entries, present.device_id(), 2).is_none());
    }

    /// R-PAIR-4: a sibling paired or revoked leaves the local device as the
    /// runtime runs it, so the change is carried in place; the local device
    /// revoked, re-keyed or on another endpoint requires a restart.
    #[test]
    fn only_a_change_of_the_local_device_requires_a_restart() {
        let local = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
        let sibling = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
        let local_entry = entry(&local, 100);
        let endpoint = local_entry.iroh_endpoint_id;

        let paired = [local_entry.clone(), entry(&sibling, 110)];
        assert!(carries_local_device(&paired, &local, endpoint));
        assert!(carries_local_device(
            std::slice::from_ref(&local_entry),
            &local,
            endpoint
        ));

        assert!(!carries_local_device(
            &[entry(&sibling, 110)],
            &local,
            endpoint
        ));
        let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(120)).unwrap();
        let mut rekeyed = entry(&replacement, 100);
        rekeyed.device_id = local.device_id();
        assert!(!carries_local_device(&[rekeyed], &local, endpoint));
        let moved = IrohEndpointId::from_bytes([101; 32]);
        assert!(!carries_local_device(&[local_entry], &local, moved));
    }
}

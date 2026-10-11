//! Every active manifest device is eligible for service. Network concurrency is
//! bounded independently and never removes a device from authority or key fan-out.

use hub_core::{
    governance::RootGovernanceEnvelope,
    manifest::{ActiveDeviceEntry, DeviceManifest},
};

#[must_use]
pub fn served_devices(
    manifest: &DeviceManifest,
    _governance: &[RootGovernanceEnvelope],
) -> Vec<ActiveDeviceEntry> {
    manifest.id_body.active_devices.as_slice().to_vec()
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::GovernanceRefs,
        ids::{IrohEndpointId, MailboxInboxId},
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};

    use super::*;
    use crate::validate_complete_governance;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                            abandon abandon abandon about";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    /// An account whose `count` devices were authorized one after another, and its governance.
    fn account_with_devices(
        count: u8,
    ) -> (
        DeviceManifest,
        Vec<RootGovernanceEnvelope>,
        Vec<DeviceKeyBundle>,
    ) {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let mut governance = Vec::new();
        let mut devices = Vec::new();
        for index in 0..count {
            let marker = 10 + index * 10;
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
            let parents = governance
                .last()
                .map(|operation: &RootGovernanceEnvelope| vec![operation.unsigned.governance_op_id])
                .unwrap_or_default();
            governance.push(
                root.authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([marker; 32]),
                    MailboxInboxId::from_bytes([1; 32]),
                    GovernanceRefs::new(parents).unwrap(),
                    u64::from(index),
                )
                .unwrap(),
            );
            devices.push(device);
        }
        let manifest = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        (manifest, governance, devices)
    }

    #[test]
    fn dm_to_an_account_with_seven_devices_slots_every_active_device() {
        let (manifest, governance, devices) = account_with_devices(7);
        assert_eq!(manifest.id_body.active_devices.len(), 7);

        let served = served_devices(&manifest, &governance);
        let mut served_ids = served
            .iter()
            .map(|entry| entry.device_id)
            .collect::<Vec<_>>();
        let mut newest = devices[..]
            .iter()
            .map(DeviceKeyBundle::device_id)
            .collect::<Vec<_>>();
        served_ids.sort_unstable();
        newest.sort_unstable();
        assert_eq!(served.len(), 7);
        assert_eq!(served_ids, newest);
        // Every peer picks the same devices, whatever order it stored the governance in.
        let mut reversed = governance.clone();
        reversed.reverse();
        assert_eq!(served_devices(&manifest, &reversed), served);
    }

    #[test]
    fn every_manifest_is_served_whole_without_governance() {
        let (manifest, _, _) = account_with_devices(3);

        assert_eq!(
            served_devices(&manifest, &[]),
            manifest.id_body.active_devices.as_slice()
        );
    }
}

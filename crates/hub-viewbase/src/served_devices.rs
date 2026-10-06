//! P-DEVICE-CAP: peers never work for more than [`MAX_ACCOUNT_DEVICES`] devices of one account.
//! The devices served are the account's most recently authorized current ones, ordered by the
//! logical height, then the operation id, of their `DeviceAuthorized` record, newest first. The
//! order reads only signed governance, so every peer picks the same devices; one left out still
//! gets the account's DMs through its siblings' DM history.

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceAuthorizedPayload, RootGovernanceEnvelope},
    ids::GovernanceOpId,
    limits::MAX_ACCOUNT_DEVICES,
    manifest::{ActiveDeviceEntry, DeviceManifest},
    wire::GovernanceActionKind,
};

/// The devices of `manifest` a peer serves. A manifest within the cap is served whole, without
/// reading `governance`; past it, `governance` (the account's operations behind `manifest`)
/// orders the devices. A device whose authorization is not among them sorts last.
#[must_use]
pub fn served_devices(
    manifest: &DeviceManifest,
    governance: &[RootGovernanceEnvelope],
) -> Vec<ActiveDeviceEntry> {
    let active = manifest.id_body.active_devices.as_slice();
    if active.len() <= MAX_ACCOUNT_DEVICES {
        return active.to_vec();
    }
    let mut ranked = active
        .iter()
        .map(|entry| (latest_authorization(entry, governance), entry))
        .collect::<Vec<_>>();
    ranked.sort_by(|(left, left_entry), (right, right_entry)| {
        right.cmp(left).then_with(|| {
            (left_entry.device_id, left_entry.device_generation)
                .cmp(&(right_entry.device_id, right_entry.device_generation))
        })
    });
    ranked
        .into_iter()
        .take(MAX_ACCOUNT_DEVICES)
        .map(|(_, entry)| entry.clone())
        .collect()
}

/// The newest `DeviceAuthorized` record of `entry` in `governance`, as its logical height and
/// operation id.
fn latest_authorization(
    entry: &ActiveDeviceEntry,
    governance: &[RootGovernanceEnvelope],
) -> Option<(u64, GovernanceOpId)> {
    governance
        .iter()
        .filter(|operation| {
            operation.unsigned.id_body.action_kind == GovernanceActionKind::AUTHORIZE
        })
        .filter(|operation| {
            decode_canonical_body::<DeviceAuthorizedPayload>(
                operation.unsigned.id_body.action_payload.as_slice(),
            )
            .is_ok_and(|payload| {
                payload.device_id == entry.device_id
                    && payload.device_generation == entry.device_generation
                    && payload.signing_public_key == entry.signing_public_key
                    && payload.encryption_public_key == entry.encryption_public_key
                    && payload.iroh_endpoint_id == entry.iroh_endpoint_id
            })
        })
        .map(|operation| {
            (
                operation.unsigned.id_body.logical_height,
                operation.unsigned.governance_op_id,
            )
        })
        .max()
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
    fn dm_to_an_account_with_seven_devices_slots_the_five_newest() {
        let (manifest, governance, devices) = account_with_devices(7);
        assert_eq!(manifest.id_body.active_devices.len(), 7);

        let served = served_devices(&manifest, &governance);
        let mut served_ids = served
            .iter()
            .map(|entry| entry.device_id)
            .collect::<Vec<_>>();
        let mut newest = devices[2..]
            .iter()
            .map(DeviceKeyBundle::device_id)
            .collect::<Vec<_>>();
        served_ids.sort_unstable();
        newest.sort_unstable();
        assert_eq!(served.len(), MAX_ACCOUNT_DEVICES);
        assert_eq!(served_ids, newest);
        // Every peer picks the same devices, whatever order it stored the governance in.
        let mut reversed = governance.clone();
        reversed.reverse();
        assert_eq!(served_devices(&manifest, &reversed), served);
    }

    #[test]
    fn an_account_within_the_cap_is_served_whole_without_governance() {
        let (manifest, _, _) = account_with_devices(3);

        assert_eq!(
            served_devices(&manifest, &[]),
            manifest.id_body.active_devices.as_slice()
        );
    }
}

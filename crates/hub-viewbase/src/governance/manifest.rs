//! Manifest projection shares stable-authority checks across both account schemas.

use super::*;

pub(super) fn derive_manifest(
    account_id: AccountId,
    accepted_count: usize,
    heads: &[GovernanceOpId],
    mailbox: Option<MailboxInboxId>,
    devices: &[DeviceGovernanceState],
) -> Result<DeviceManifest, ManifestError> {
    let mailbox_inbox_id = mailbox.ok_or(ManifestError::MissingMailbox)?;
    let (generation, governance_heads, active_devices) =
        manifest_parts(accepted_count, heads, devices)?;
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads,
        active_devices,
        mailbox_inbox_id,
    };
    let manifest_id = derive_manifest_id(&id_body).map_err(|_| ManifestError::Encoding)?;
    Ok(DeviceManifest {
        version: WireVersion::new(),
        manifest_id,
        id_body,
    })
}

pub(super) fn derive_current_manifest(
    account_id: AccountId,
    accepted_count: usize,
    heads: &[GovernanceOpId],
    devices: &[DeviceGovernanceState<hub_core::account_format_next::DeviceAuthorizedPayload>],
) -> Result<hub_core::account_format_next::DeviceManifest, ManifestError> {
    let (generation, governance_heads, active_devices) =
        manifest_parts(accepted_count, heads, devices)?;
    let id_body = hub_core::account_format_next::ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads,
        active_devices,
        ext: Default::default(),
    };
    let manifest_id = hub_core::account_format_next::derive_manifest_id(&id_body)
        .map_err(|_| ManifestError::Encoding)?;
    Ok(hub_core::account_format_next::DeviceManifest {
        version: WireVersion::new(),
        manifest_id,
        id_body,
    })
}

fn manifest_parts<A: Authorization>(
    accepted_count: usize,
    heads: &[GovernanceOpId],
    devices: &[DeviceGovernanceState<A>],
) -> Result<(u32, hub_core::governance::GovernanceRefs, ActiveDevices), ManifestError> {
    if heads.len() > GOVERNANCE_HEADS_PARENTS {
        return Err(ManifestError::TooManyGovernanceHeads {
            actual: heads.len(),
            limit: GOVERNANCE_HEADS_PARENTS,
        });
    }
    let generation =
        u32::try_from(accepted_count).map_err(|_| ManifestError::GenerationOverflow)?;
    let mut active = Vec::new();
    for device in devices {
        let Some(state) = device.generations.last() else {
            continue;
        };
        if state.conflicting_authorizations && !state.conflict_resolved {
            return Err(ManifestError::ConflictingAuthorization);
        }
        if !state.active {
            continue;
        }
        let authorization = state
            .authorization
            .as_ref()
            .ok_or(ManifestError::Encoding)?;
        active.push(ActiveDeviceEntry {
            device_id: device.device_id,
            device_generation: state.device_generation,
            signing_public_key: authorization.signing_key(),
            encryption_public_key: authorization.encryption_key(),
            iroh_endpoint_id: authorization.endpoint(),
        });
    }
    if active.is_empty() {
        return Err(ManifestError::ZeroActiveDevices);
    }
    if active.len() > ACTIVE_DEVICES {
        return Err(ManifestError::TooManyActiveDevices {
            actual: active.len(),
            limit: ACTIVE_DEVICES,
        });
    }
    for (index, entry) in active.iter().enumerate() {
        for other in active.iter().skip(index + 1) {
            if entry.signing_public_key == other.signing_public_key {
                return Err(ManifestError::SigningKeyReuse);
            }
            if entry.encryption_public_key == other.encryption_public_key {
                return Err(ManifestError::EncryptionKeyReuse);
            }
            if entry.iroh_endpoint_id == other.iroh_endpoint_id {
                return Err(ManifestError::IrohEndpointIdReuse);
            }
        }
    }
    Ok((
        generation,
        hub_core::governance::GovernanceRefs::new(heads.to_vec())
            .map_err(|_| ManifestError::Encoding)?,
        ActiveDevices::new(active).map_err(|_| ManifestError::Encoding)?,
    ))
}

//! Words restore approves only this device's held slot keys in verified recovered rosters.
//! Existing MRS, grant decisions and other device slots remain byte exact.
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, decode_canonical_body},
    governance::DeviceAuthorizedPayload,
    mailbox::{provisioning::RosterSlot, ticket::DeviceCertificate},
    wire::{Ed25519Signature, GovernanceActionKind},
};
use hub_crypto::{
    DeviceKeyBundle, RootVaultSession,
    mailbox::{slot_id, verify_roster},
};
use hub_store::mailbox::{MailboxError, MailboxResult};

pub(in crate::account_restore) fn admit(
    app: &crate::HubApp,
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
) -> MailboxResult<()> {
    #[cfg(test)]
    if app
        .account_restore
        .fail_slot_admissions
        .fetch_update(
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
            |remaining| remaining.checked_sub(1),
        )
        .is_ok()
    {
        return Err(MailboxError::StateChanged);
    }
    let account = root.root().account_id();
    let current = app
        .current_manifest_authority(account)
        .map_err(|_| MailboxError::PendingAuthority)?;
    let authority =
        hub_viewbase::ValidatedMailboxAuthority::validate(account, current.operations().to_vec())?;
    let manifest = authority
        .manifest()
        .map_err(|_| MailboxError::PendingAuthority)?;
    if !manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == device.device_id()
                && entry.device_generation == device.generation()
                && entry.signing_public_key == device.signing_key().public_key()
                && entry.encryption_public_key == device.encryption_key().public_key()
        })
    {
        return Err(MailboxError::PendingAuthority);
    }
    let own_authority = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority.clone())?;
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let certificate = certificate(root, device, &authority, &state.certificates)?;
    let mut certificates = state.certificates.into_inner();
    let previous = certificates.iter().position(|entry| {
        entry
            .decode()
            .is_ok_and(|entry| entry.device_id == device.device_id())
    });
    let mut changed = previous.is_none_or(|index| certificates.get(index) != Some(&certificate));
    if let Some(index) = previous {
        *certificates
            .get_mut(index)
            .ok_or(MailboxError::StateChanged)? = certificate;
    } else {
        certificates.push(certificate);
    }
    certificates.sort_by_key(|entry| entry.decode().map(|entry| entry.device_id).ok());
    state.certificates = BoundedVec::new(certificates)
        .map_err(|_| MailboxError::InvalidInput("restored device certificate bound"))?;
    let catalog = app.mailbox_catalog()?;
    let mut rosters = Vec::new();
    for exact in state.rosters.as_slice() {
        let replacement = roster(root, device, exact, &catalog)?;
        changed |= replacement != *exact;
        rosters.push(replacement);
    }
    if !changed {
        app.store().install_pairing_mailbox(own_authority, None)?;
        return Ok(());
    }
    state.rosters =
        BoundedVec::new(rosters).map_err(|_| MailboxError::InvalidInput("restored store bound"))?;
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, state, |service| {
            catalog.pin(service).map(|pin| pin.service_key())
        })?;
    app.store()
        .install_pairing_mailbox(own_authority, Some(prepared))?;
    Ok(())
}

fn certificate(
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
    authority: &hub_viewbase::ValidatedMailboxAuthority,
    certificates: &BoundedVec<CanonicalBytes<DeviceCertificate, 262>, 32>,
) -> MailboxResult<CanonicalBytes<DeviceCertificate, 262>> {
    let operation = authority
        .operations()
        .iter()
        .filter(|op| op.unsigned.id_body.action_kind == GovernanceActionKind::AUTHORIZE)
        .filter_map(|op| {
            decode_canonical_body::<DeviceAuthorizedPayload>(
                op.unsigned.id_body.action_payload.as_slice(),
            )
            .ok()
            .map(|payload| (op, payload))
        })
        .filter(|(_, payload)| {
            payload.device_id == device.device_id()
                && payload.device_generation == device.generation()
                && payload.signing_public_key == device.signing_key().public_key()
                && payload.encryption_public_key == device.encryption_key().public_key()
        })
        .max_by_key(|(op, _)| op.unsigned.id_body.logical_height)
        .map(|(op, _)| op)
        .ok_or(MailboxError::PendingAuthority)?;
    let previous = certificates
        .as_slice()
        .iter()
        .find(|entry| {
            entry
                .decode()
                .is_ok_and(|entry| entry.device_id == device.device_id())
        })
        .map(|entry| entry.decode())
        .transpose()?;
    let certificate = DeviceCertificate {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_key: device.signing_key().public_key().into_bytes(),
        encryption_key: device.encryption_key().public_key().into_bytes(),
        pending: false,
        authorization_id: operation.unsigned.governance_op_id.into_bytes(),
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: previous.map(|entry| entry.ext).unwrap_or_default(),
    };
    Ok(CanonicalBytes::from_value(
        &root.root().sign_mailbox_device_certificate(certificate)?,
    )?)
}

fn roster(
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
    exact: &CanonicalBytes<hub_core::mailbox::provisioning::RootSlotRoster, 11368>,
    catalog: &hub_net::mailbox_catalog::MailboxCatalog,
) -> MailboxResult<CanonicalBytes<hub_core::mailbox::provisioning::RootSlotRoster, 11368>> {
    let mut roster = exact.decode()?;
    let pin = catalog
        .pin(roster.store_id)
        .ok_or(MailboxError::PendingAuthority)?
        .service_key();
    let recovery = root.mailbox_root(roster.store_id)?;
    verify_roster(&roster, pin, roster.store_id, recovery.allocation())?;
    let slot = device.derive_mailbox_slot(roster.store_id, roster.allocation)?;
    let id = slot_id(slot.public_key(), roster.store_id)?;
    if roster
        .slots
        .as_slice()
        .iter()
        .any(|entry| entry.decode().is_ok_and(|entry| entry.slot == id))
    {
        return Ok(exact.clone());
    }
    let mut slots = roster.slots.into_inner();
    slots.push(CanonicalBytes::from_value(&RosterSlot {
        slot: id,
        slot_key: slot.public_key().into_bytes(),
        pending: false,
        activation_rule: None,
        ext: Default::default(),
    })?);
    slots.sort_by_key(|entry| entry.decode().map(|entry| entry.slot).ok());
    roster.slots =
        BoundedVec::new(slots).map_err(|_| MailboxError::InvalidInput("restored slot bound"))?;
    roster.revision = roster
        .revision
        .checked_add(1)
        .ok_or(MailboxError::Integrity("roster revision"))?;
    Ok(CanonicalBytes::from_value(
        &recovery
            .recovery_signing()
            .sign_root_slot_roster(pin, roster)?,
    )?)
}

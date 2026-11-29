//! Root approves the exact certificate only after every current device has proved its own slot.
use super::*;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        provisioning::{RootSlotRoster, RosterSlot},
        storage_types::client_enrollment::ClientPendingEnrollment,
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{
    MailboxSecret, SlotProposalContext, enrollment_readiness, verify_slot_proposal_batch,
};
use hub_store::mailbox::MailboxError;

/// Completes one attended enrollment; a missing/offline device stays pending without a roster write.
/// Additions preserve authority access; removing a selected source rotates it.
pub fn complete_store_enrollment(
    app: &HubApp,
    root: &RootVaultSession,
    store: StoreId,
    now_ms: u64,
) -> Result<bool, InitialSetupError> {
    complete(app, root, store, now_ms, true)
}

pub(in crate::mailbox) fn complete_staged(
    app: &HubApp,
    root: &RootVaultSession,
    store: StoreId,
    now_ms: u64,
) -> Result<bool, InitialSetupError> {
    complete(app, root, store, now_ms, false)
}

fn complete(
    app: &HubApp,
    root: &RootVaultSession,
    store: StoreId,
    now_ms: u64,
    advertise: bool,
) -> Result<bool, InitialSetupError> {
    let account = root.root().account_id();
    app.store()
        .mailbox()
        .check_store_enrollment_limit(account, store)?;
    // In a staged switch, installing an image that names every checked store completes each
    // matching advisory enrollment in the same write. A later pass over the switch's stale pending
    // list therefore finds no row: the roster is already installed, so that target is done. An
    // attended completion has no such image: a missing row means the enrollment was abandoned
    // (for example its source left the configuration), so it fails.
    let pending = match app
        .store()
        .mailbox()
        .store_enrollment_readiness(account, store)
    {
        Ok(pending) => pending,
        Err(MailboxError::NotFound) if !advertise => return Ok(true),
        Err(error) => return Err(error.into()),
    };
    if !pending.missing.is_empty() {
        return Ok(false);
    }
    let catalog = app.mailbox_catalog()?;
    let pin = catalog.pin(store).ok_or(InitialSetupError::Binding)?;
    super::super::initial_setup::InitialStore::from_pending(root, pin, &pending, now_ms)?;
    let authority = app
        .store()
        .mailbox()
        .load_control_authority(account, account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let manifest = authority
        .manifest()
        .map_err(|_| InitialSetupError::Binding)?;
    let proofs = app.store().mailbox().enrollment_proposals(account)?;
    let batches = proofs
        .iter()
        .filter(|row| row.store == store)
        .flat_map(|row| row.proposals.as_slice())
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()?;
    let Some(slots) = validated_slots(manifest, &pending, &batches)? else {
        return Ok(false);
    };
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let prior = state
        .rosters
        .as_slice()
        .iter()
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|roster| roster.store_id == store);
    let restricted = !advertise
        && prior.as_ref().is_some_and(|roster| {
            roster.ext.closed == Some(true) || roster.ext.provisional == Some(true)
        });
    let mut roster = approve_roster(root, pin.service_key(), state.epoch, &pending, prior, slots)?;
    if restricted {
        roster.ext.provisional = Some(true);
        roster = root
            .mailbox_root(store)?
            .recovery_signing()
            .sign_root_slot_roster(pin.service_key(), roster)?;
    }
    let mut rosters = state.rosters.into_inner();
    rosters.retain(|value| {
        value
            .decode()
            .map_or(true, |roster| roster.store_id != store)
    });
    rosters.push(CanonicalBytes::from_value(&roster)?);
    rosters.sort_by_key(|value| value.decode().map(|roster| roster.store_id).ok());
    state.rosters = BoundedVec::new(rosters)?;
    state.publisher_revision = state
        .publisher_revision
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    let owner = app
        .store()
        .mailbox()
        .current_control_image(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let authority_secret = MailboxSecret::from_bytes(owner.row().authority_mrs.into());
    if advertise {
        add_discovery_source(
            root,
            &mut state,
            &pending,
            &app.mailbox_providers()?,
            &authority_secret,
        )?;
    }
    let prepared_authority = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)?;
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, state, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })?;
    app.store()
        .install_pairing_mailbox(prepared_authority, Some(prepared))?;
    app.signal_mailbox_work(account);
    app.notify_account_state_changed(account);
    app.wake_account_sync_from_sibling(account);
    Ok(true)
}

fn add_discovery_source(
    root: &RootVaultSession,
    state: &mut hub_core::mailbox::sync_types::MailboxSyncState,
    pending: &ClientPendingEnrollment,
    providers: &[StoreId],
    authority_secret: &MailboxSecret,
) -> Result<(), InitialSetupError> {
    let locator = state.own_authority.decode()?;
    let mut sources = Vec::new();
    let mut included = false;
    for value in locator.routes.as_slice() {
        let route = value.decode()?;
        if route.store.decode()?.store_id == pending.store {
            included = true;
        }
        if !providers.contains(&pending.store)
            || providers.contains(&route.store.decode()?.store_id)
        {
            sources.push(super::super::discovery_binding::DiscoverySource {
                introduction: route.store,
                ext: route.ext,
            });
        }
    }
    if included && sources.len() == locator.routes.len() {
        return Ok(());
    }
    if !included {
        sources.push(super::super::discovery_binding::DiscoverySource {
            introduction: pending.introduction.clone(),
            ext: Default::default(),
        });
    }
    let additive = sources.len() == locator.routes.len() + 1;
    rebind_discovery(root, state, sources, additive.then_some(authority_secret))
}

pub(in crate::mailbox) fn rebind_discovery(
    root: &RootVaultSession,
    state: &mut hub_core::mailbox::sync_types::MailboxSyncState,
    sources: Vec<super::super::discovery_binding::DiscoverySource>,
    preserved_authority: Option<&MailboxSecret>,
) -> Result<(), InitialSetupError> {
    let locator = state.own_authority.decode()?;
    let old_bootstrap = state.root_bootstrap.decode()?;
    let previous_key_epoch = state.ext.key_epoch(state.authority_epoch);
    state.authority_epoch = state
        .authority_epoch
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    state.request_epoch = state
        .request_epoch
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    let secret = MailboxSecret::from_bytes(state.mrs.into());
    state.ext.key_epoch = Some(if preserved_authority.is_some() {
        previous_key_epoch
    } else {
        state.authority_epoch
    });
    let mut binding = super::super::discovery_binding::compose(
        preserved_authority.unwrap_or(&secret),
        &secret,
        state.authority_epoch,
        state.ext.key_epoch(state.authority_epoch),
        state.request_epoch,
        state.rosters.as_slice(),
        sources,
        state.grants.as_slice().to_vec(),
    )?;
    binding.authority.ext = locator.ext;
    binding.bootstrap.ext.unknown = old_bootstrap.ext.unknown;
    state.own_authority = CanonicalBytes::from_value(&binding.authority)?;
    state.root_bootstrap = CanonicalBytes::from_value(
        &root
            .root()
            .sign_mailbox_request_bootstrap(binding.bootstrap)?,
    )?;
    state.grants = binding.grants;
    Ok(())
}

/// A verified slot proposal with the device and generation whose batch proved it: the roster
/// binds each slot to its device, so a later revocation can drop it.
pub(in crate::mailbox) type DeviceSlotProposal = (
    hub_core::mailbox::bootstrap::SlotProposal,
    hub_core::ids::DeviceId,
    u32,
);

pub(in crate::mailbox) fn validated_slots(
    manifest: &hub_core::manifest::DeviceManifest,
    pending: &ClientPendingEnrollment,
    batches: &[hub_core::mailbox::bootstrap::SlotProposalBatch],
) -> Result<Option<Vec<DeviceSlotProposal>>, InitialSetupError> {
    let context = SlotProposalContext::enrollment(&pending.certificate.decode()?)?;
    let verified = batches
        .iter()
        .filter(|batch| {
            manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == batch.device && entry.device_generation == batch.generation
                })
        })
        .map(|batch| verify_slot_proposal_batch(batch, &context, manifest))
        .collect::<Result<Vec<_>, _>>()?;
    if !enrollment_readiness(manifest, &context, &verified)?.is_ready() {
        return Ok(None);
    }
    let slots = verified
        .iter()
        .flat_map(|batch| {
            let batch = batch.batch();
            batch
                .proposals
                .as_slice()
                .iter()
                .map(move |value| (value, batch.device, batch.generation))
        })
        .map(|(value, device, generation)| Ok((value.decode()?, device, generation)))
        .collect::<Result<Vec<_>, hub_core::codec::CanonicalWireError>>()?;
    Ok(Some(slots))
}

pub(in crate::mailbox) fn approve_roster(
    root: &RootVaultSession,
    service_key: hub_core::wire::Ed25519PublicKey,
    epoch: u32,
    pending: &ClientPendingEnrollment,
    prior: Option<RootSlotRoster>,
    slots: Vec<DeviceSlotProposal>,
) -> Result<RootSlotRoster, InitialSetupError> {
    let mut enrolled = Vec::new();
    for (proof, device, generation) in slots {
        let previous = prior
            .as_ref()
            .map(|roster| roster.slots.as_slice())
            .unwrap_or(&[])
            .iter()
            .map(|value| value.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|slot| slot.slot == proof.slot);
        if previous
            .as_ref()
            .is_some_and(|slot| slot.slot_key != proof.slot_key)
        {
            return Err(MailboxError::Conflict.into());
        }
        enrolled.push(CanonicalBytes::from_value(
            &RosterSlot {
                slot: proof.slot,
                slot_key: proof.slot_key,
                pending: false,
                activation_rule: None,
                ext: previous.map(|slot| slot.ext).unwrap_or_default(),
            }
            .bound_to(device, generation),
        )?);
    }
    enrolled.sort_by_key(|value| value.decode().map(|slot| slot.slot).ok());
    let certificate = pending.certificate.decode()?;
    let store = pending.store;
    let derived = root.mailbox_root(store)?;
    let mut roster = RootSlotRoster {
        store_id: store,
        allocation: certificate.allocation,
        recovery_key: certificate.recovery_key,
        recovery_encryption_key: certificate.recovery_encryption_key,
        plan: certificate.plan,
        certificate: pending.certificate.clone(),
        revision: prior.as_ref().map_or(Ok(1), |roster| {
            roster
                .revision
                .checked_add(1)
                .ok_or(InitialSetupError::Binding)
        })?,
        epoch,
        slots: BoundedVec::new(enrolled)?,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: prior.map(|roster| roster.ext).unwrap_or_default(),
    };
    root.root().bind_mailbox_roster(service_key, &mut roster)?;
    roster.ext.introduction = Some(pending.introduction.clone());
    roster.ext.closed = Some(false);
    roster.ext.provisional = Some(false);
    let roster = derived
        .recovery_signing()
        .sign_root_slot_roster(service_key, roster)?;
    Ok(roster)
}

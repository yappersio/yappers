//! Root approves the exact certificate only after every current device has proved its own slot.
use super::*;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        provisioning::{RootSlotRoster, RosterSlot},
        replies::DescribeReply,
        storage_types::client_enrollment::ClientPendingEnrollment,
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{
    MailboxSecret, SlotProposalContext, enrollment_readiness, verify_slot_proposal_batch,
};
use hub_store::mailbox::MailboxError;

/// Completes one attended enrollment; a missing/offline device stays pending without a roster write.
/// Adding a source preserves authority access; the root-signed discovery version still advances.
pub fn complete_store_enrollment(
    app: &HubApp,
    root: &RootVaultSession,
    store: StoreId,
    now_ms: u64,
) -> Result<bool, InitialSetupError> {
    let account = root.root().account_id();
    app.store()
        .mailbox()
        .check_store_enrollment_limit(account, store)?;
    let pending = app
        .store()
        .mailbox()
        .store_enrollment_readiness(account, store)?;
    if !pending.missing.is_empty() {
        return Ok(false);
    }
    let catalog = app.mailbox_catalog()?;
    let pin = catalog.pin(store).ok_or(InitialSetupError::Binding)?;
    let route = hub_net::mailbox_probe::verify_description(
        pin,
        &DescribeReply {
            descriptor: pending.descriptor.clone(),
            introduction: pending.introduction.clone(),
            certificate: Some(pending.certificate.clone()),
            server_time_ms: None,
            ext: Default::default(),
        },
        now_ms,
    )?;
    super::super::initial_setup::InitialStore::verified(
        root,
        &route,
        pending.certificate.clone(),
        now_ms,
    )?;
    let authority = app
        .store()
        .mailbox()
        .load_control_authority(account, account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let manifest = authority
        .manifest()
        .map_err(|_| InitialSetupError::Binding)?;
    let Some(slots) = validated_slots(app, account, store, manifest, &pending)? else {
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
    let roster = approve_roster(root, pin.service_key(), state.epoch, &pending, prior, slots)?;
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
    add_discovery_source(root, &mut state, &pending, &authority_secret)?;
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
    app.wake_account_sync_from_sibling(account);
    Ok(true)
}

fn add_discovery_source(
    root: &RootVaultSession,
    state: &mut hub_core::mailbox::sync_types::MailboxSyncState,
    pending: &ClientPendingEnrollment,
    authority_secret: &MailboxSecret,
) -> Result<(), InitialSetupError> {
    let locator = state.own_authority.decode()?;
    let old_bootstrap = state.root_bootstrap.decode()?;
    let mut sources = Vec::new();
    for value in locator.routes.as_slice() {
        let route = value.decode()?;
        if route.store.decode()?.store_id == pending.store {
            return Ok(());
        }
        sources.push(super::super::discovery_binding::DiscoverySource {
            introduction: route.store,
            ext: route.ext,
        });
    }
    sources.push(super::super::discovery_binding::DiscoverySource {
        introduction: pending.introduction.clone(),
        ext: Default::default(),
    });
    state.ext.key_epoch = Some(state.ext.key_epoch(state.authority_epoch));
    state.authority_epoch = state
        .authority_epoch
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    state.request_epoch = state
        .request_epoch
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    let secret = MailboxSecret::from_bytes(state.mrs.into());
    let mut binding = super::super::discovery_binding::compose(
        authority_secret,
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

fn validated_slots(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    store: StoreId,
    manifest: &hub_core::manifest::DeviceManifest,
    pending: &ClientPendingEnrollment,
) -> Result<Option<Vec<hub_core::mailbox::bootstrap::SlotProposal>>, InitialSetupError> {
    let proofs = app
        .store()
        .mailbox()
        .enrollment_proposals(account)?
        .into_iter()
        .find(|row| row.store == store)
        .ok_or(MailboxError::PendingAuthority)?;
    let context = SlotProposalContext::enrollment(&pending.certificate.decode()?)?;
    let batches = proofs
        .proposals
        .as_slice()
        .iter()
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()?;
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
        .flat_map(|batch| batch.batch().proposals.as_slice())
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(slots))
}

fn approve_roster(
    root: &RootVaultSession,
    service_key: hub_core::wire::Ed25519PublicKey,
    epoch: u32,
    pending: &ClientPendingEnrollment,
    prior: Option<RootSlotRoster>,
    slots: Vec<hub_core::mailbox::bootstrap::SlotProposal>,
) -> Result<RootSlotRoster, InitialSetupError> {
    let mut enrolled = Vec::new();
    for proof in slots {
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
        enrolled.push(CanonicalBytes::from_value(&RosterSlot {
            slot: proof.slot,
            slot_key: proof.slot_key,
            pending: false,
            activation_rule: None,
            ext: previous.map(|slot| slot.ext).unwrap_or_default(),
        })?);
    }
    enrolled.sort_by_key(|value| value.decode().map(|slot| slot.slot).ok());
    let certificate = pending.certificate.decode()?;
    let store = pending.store;
    let derived = root.mailbox_root(store)?;
    let roster = derived.recovery_signing().sign_root_slot_roster(
        service_key,
        RootSlotRoster {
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
        },
    )?;
    Ok(roster)
}

//! Attended provider checks and typed consent; draft settings never publish tickets.
#![allow(clippy::too_many_arguments)]
#[cfg(test)]
mod tests;
use super::initial_setup::InitialSetupError;
use crate::HubApp;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        copy::{Copy, CopyHeader, Inner, InnerKind, SizeClass, Wake},
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
        ids::StoreId,
        inbox::{Ack, AckDisposition, AckEntry, Get},
        ops::FrameKind,
        provisioning::RootSlotRoster,
        requests::{Auth, AuthRole, ControlMutation, GrantBatch, Put},
        storage_types::client_enrollment::{ClientMailboxCheck, ClientPendingEnrollment},
    },
    wire::Ed25519Signature,
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, RootVaultSession,
    mailbox::{MailboxSecret, MailboxSigningKey, SealedOuter, open_outer, seal_outer, slot_id},
};
use hub_net::{
    IrohEndpoint,
    mailbox_catalog::MailboxCatalog,
    protocols::mailbox::{AuthenticatedReader, MailboxClient, MailboxSession},
};
use hub_store::mailbox::{MailboxError, MailboxResult, tickets::TicketState};
use std::sync::Arc;

#[cfg(test)]
thread_local! {
    static DISCOVERY_CHECKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
fn take_discovery_checks_for_test() -> u64 {
    DISCOVERY_CHECKS.with(|count| count.replace(0))
}

/// Exact English typed confirmation, required for each newly checked selection.
pub const CONFIRM_EN: &str = "I know what I'm doing";
/// Exact Turkish typed confirmation, required for each newly checked selection.
pub const CONFIRM_TR: &str = "Ne yaptığımı biliyorum";

/// Per-provider check evidence; failed or skipped rows never count as passed.
#[derive(serde::Serialize)]
pub struct MailboxCheckReport {
    /// Selected service identity.
    pub store: StoreId,
    /// Passed bits: identity, Describe, account, allocation, write, read.
    pub passed: u8,
    /// Stable plain-language reason selected by the shell's EN/TR catalog.
    pub reason: Option<&'static str>,
    /// Corrected time of the completed check.
    pub checked_at: u64,
}

/// Binds checks and consent to the exact service bytes and ordered selected providers.
pub fn selection_fingerprint(catalog: &MailboxCatalog, providers: &[StoreId]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&catalog.fingerprint());
    for provider in providers {
        hash.update(provider.as_bytes());
    }
    *hash.finalize().as_bytes()
}

fn generation(
    app: &HubApp,
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
) -> MailboxResult<u32> {
    let identity = app
        .store()
        .local_identity()?
        .ok_or(MailboxError::PendingAuthority)?;
    if identity.kind() != hub_store::LocalIdentityKind::Root
        || identity.account_id() != root.root().account_id()
        || identity.device_id() != device.device_id()
    {
        return Err(MailboxError::InvalidInput("main device required"));
    }
    app.store()
        .mailbox()
        .check_current_device(identity.account_id(), device)?;
    Ok(app
        .store()
        .mailbox()
        .current_control_image(identity.account_id())?
        .ok_or(MailboxError::PendingAuthority)?
        .row()
        .authority_epoch)
}

/// Runs one actual allocation/WRITE/Get round trip without changing the advertised providers.
pub async fn check_mailbox(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    catalog: Arc<MailboxCatalog>,
    providers: &[StoreId],
    store: StoreId,
    now: u64,
) -> MailboxCheckReport {
    check_provider(
        app, root, endpoint, device, catalog, providers, store, now, false,
    )
    .await
}

async fn check_provider(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    catalog: Arc<MailboxCatalog>,
    providers: &[StoreId],
    store: StoreId,
    now: u64,
    final_check: bool,
) -> MailboxCheckReport {
    let account = root.root().account_id();
    let mut report = MailboxCheckReport {
        store,
        passed: 0,
        reason: None,
        checked_at: now,
    };
    let result = async {
        let source_generation = generation(app, root, device)?;
        if !providers.contains(&store) || !(1..=2).contains(&providers.len()) {
            return Err(InitialSetupError::Binding);
        }
        let configured = catalog.get(store).ok_or(InitialSetupError::Binding)?;
        let selection = selection_fingerprint(&catalog, providers);
        let existing = app.store().mailbox().mailbox_check(account, store)?;
        let saved_roster = existing.as_ref().and_then(|check| check.roster.clone());
        let restore_existing = existing.as_ref().is_some_and(|check| {
            check.restore_closed && check.source_generation == source_generation
        });
        if final_check
            && existing.as_ref().is_some_and(|check| {
                check.final_verification
                    && check.confirmed
                    && check.passed == 63
                    && !check.cleanup_pending
                    && check.selection == selection
                    && check.source_generation == source_generation
                    && check.checked_at <= now
                    && now.saturating_sub(check.checked_at) <= 120_000
            })
        {
            report.passed = 63;
            return Ok(());
        }
        let confirmed = final_check
            && existing.as_ref().is_some_and(|old| {
                old.confirmed
                    && old.selection == selection
                    && (old.source_generation == source_generation
                        || old.source_generation.checked_add(1) == Some(source_generation))
            });
        if existing
            .as_ref()
            .is_some_and(|old| now.saturating_sub(old.started_at) < 60_000 && !old.cleanup_pending)
        {
            report.reason = Some("check_too_soon");
            return Err(InitialSetupError::Binding);
        }
        let mut check = if let Some(old) = existing.filter(|old| old.cleanup_pending) {
            old
        } else {
            let mut random = [[0; 32]; 4];
            for value in &mut random {
                hub_crypto::OsEntropy.fill(value)?;
            }
            let [challenge, seed, grant_tag, write_seed] = random;
            ClientMailboxCheck {
                account,
                store,
                device: device.device_id(),
                source_generation,
                selection,
                started_at: now,
                checked_at: 0,
                challenge,
                seed,
                grant_tag,
                write_seed,
                admission: None,
                roster: None,
                copy: None,
                passed: 0,
                cleanup_pending: false,
                confirmed,
                final_verification: final_check,
                restore_closed: false,
                probe_slot: hub_core::mailbox::ids::SlotId::from_bytes([0; 16]),
                ext: Default::default(),
            }
        };
        if check.device != device.device_id()
            || !check.cleanup_pending
                && (check.selection != selection || check.source_generation != source_generation)
        {
            return Err(InitialSetupError::Binding);
        }
        check.passed = 1;
        report.passed = 1;
        app.store().mailbox().save_mailbox_check(&check)?;
        let resources = app.mailbox_resources.get(account)?;
        let mut opportunity = resources.fetch.begin_wait().await?;
        let deadline = opportunity.deadline();
        let client = MailboxClient::new();
        let admitted = signup_checked(
            app,
            root,
            endpoint,
            configured,
            &client,
            &mut opportunity,
            now,
            &mut report,
        )
        .await?;
        check.passed = 7;
        report.passed = 7;
        let pending = ClientPendingEnrollment {
            account,
            store,
            certificate: admitted.certificate.clone(),
            descriptor: admitted.descriptor,
            introduction: admitted.introduction,
            missing: BoundedVec::new(Vec::new())?,
            ext: Default::default(),
        };
        check.admission = Some(CanonicalBytes::from_value(&pending)?);
        let prior = app
            .store()
            .mailbox()
            .store_control(account, store)?
            .map(|row| row.roster.decode())
            .transpose()?;
        check.restore_closed = !final_check
            && (restore_existing
                || prior
                    .as_ref()
                    .is_some_and(|roster| roster.ext.closed == Some(true)));
        let highest = saved_roster
            .as_ref()
            .map(|roster| roster.decode())
            .transpose()?;
        let mut roster = if let Some(prior) = prior {
            if highest
                .as_ref()
                .is_some_and(|saved| saved.revision > prior.revision)
            {
                highest.ok_or(InitialSetupError::Binding)?
            } else {
                prior
            }
        } else if let Some(roster) = &check.roster {
            roster.decode()?
        } else {
            let batch = device
                .mailbox_enrollment_signer()
                .propose(account, &admitted.certificate.decode()?)?;
            let slots = batch
                .proposals
                .as_slice()
                .iter()
                .map(|slot| Ok((slot.decode()?, batch.device, batch.generation)))
                .collect::<Result<Vec<_>, hub_core::codec::CanonicalWireError>>()?;
            let epoch = app
                .store()
                .mailbox()
                .current_control_image(account)?
                .ok_or(MailboxError::PendingAuthority)?
                .row()
                .epoch;
            super::enrollment::complete::approve_roster(
                root,
                configured.pin().service_key(),
                epoch,
                &pending,
                None,
                slots,
            )?
        };
        if roster.ext.closed == Some(true) {
            roster.revision = roster
                .revision
                .checked_add(1)
                .ok_or(InitialSetupError::Binding)?;
            roster.ext.closed = Some(false);
            roster.ext.provisional = Some(!final_check);
            roster = root
                .mailbox_root(store)?
                .recovery_signing()
                .sign_root_slot_roster(configured.pin().service_key(), roster)?;
        }
        check.probe_slot = slot_id(
            device
                .derive_mailbox_slot(store, roster.allocation)?
                .public_key(),
            store,
        )?;
        check.roster = Some(CanonicalBytes::from_value(&roster)?);
        // All remote effects use the original account opportunity deadline.
        app.store().mailbox().save_mailbox_check(&check)?;
        let destination = hub_net::IrohEndpointAddr::new(
            hub_net::IrohEndpointId::from_bytes(&pending.introduction.decode()?.endpoint)
                .map_err(|_| InitialSetupError::Binding)?,
        );
        let destination = configured
            .trusted_relays()
            .iter()
            .fold(destination, |addr, relay| {
                addr.with_relay_url(relay.clone())
            });
        let _trust = hub_net::trust_relays_for_attempt(
            endpoint.id(),
            destination.id,
            configured.trusted_relays().iter().cloned(),
        );
        let result = tokio::time::timeout_at(deadline, async {
            let session = client
                .connect(endpoint, destination.clone())
                .await
                .map_err(super::fetch::FetchError::from)?;
            let slot_key = device.derive_mailbox_slot(store, roster.allocation)?;
            let slot = slot_id(slot_key.public_key(), store)?;
            let mut install = ControlMutation {
                roster: CanonicalBytes::from_value(&roster)?,
                actor_slot: slot,
                activation: None,
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            };
            let install_id = id()?;
            install.signature = slot_key.sign_command(
                session.binding().exporter(),
                &install_id,
                FrameKind::ALLOCATE.code(),
                &install.unsigned_bytes()?,
            )?;
            let reply = opportunity
                .publish_roster(&session, install_id, FrameKind::ALLOCATE, &install)
                .await?;
            if reply.state == hub_core::mailbox::replies::ControlState::FENCED {
                return Err(InitialSetupError::Binding);
            }
            if check.restore_closed {
                install_probe_roster(app, &catalog, &roster)?;
            }
            let reader = authenticate(&session, &slot_key, &roster, slot).await?;
            check.passed = 15;
            report.passed = 15;
            if check.cleanup_pending {
                cleanup(&reader, &check, &roster).await?;
                observe_probe_cleanup(
                    app,
                    device,
                    configured.pin().service_key(),
                    &reader,
                    &roster,
                )
                .await?;
                close_checked_source(
                    app,
                    root,
                    device,
                    &catalog,
                    &session,
                    &mut check,
                    &mut roster,
                )
                .await?;
                check.cleanup_pending = false;
                check.copy = None;
                check.passed = 0;
                app.store().mailbox().save_mailbox_check(&check)?;
                return Err(InitialSetupError::Binding);
            }
            let tag = check.grant_tag;
            let grant = hub_core::mailbox::allocation_binding::grant_id(roster.allocation, &tag)
                .map_err(|_| InitialSetupError::Binding)?;
            let write = MailboxSigningKey::from_seed(check.write_seed.into());
            let policy = grant_update(&check, &roster, GrantState::ACTIVE, 1)?;
            check.cleanup_pending = true;
            app.store().mailbox().save_mailbox_check(&check)?;
            let reply = opportunity
                .publish_grants(
                    &reader,
                    id()?,
                    &GrantBatch {
                        grants: BoundedVec::new(vec![policy])?,
                        ext: Default::default(),
                    },
                )
                .await?;
            if reply.results.as_slice().iter().any(|r| {
                r.decode().map_or(true, |r| {
                    r.state != hub_core::mailbox::inbox::GrantResultState::APPLIED
                })
            }) {
                return Err(InitialSetupError::Binding);
            }
            let owner = app
                .store()
                .mailbox()
                .current_control_image(account)?
                .ok_or(MailboxError::PendingAuthority)?;
            let outer =
                MailboxSecret::from_bytes(owner.row().mrs.into()).outer_key(store, roster.epoch)?;
            let inner = Inner {
                kind: InnerKind::TICKET_EXCHANGE,
                not_after: now.saturating_add(600_000),
                authority: None,
                artifact: BoundedBytes::new(check.challenge.to_vec())?,
                ext: Default::default(),
            };
            let header = CanonicalBytes::from_value(&CopyHeader {
                copy_id: hub_core::mailbox::ids::CopyId::from_bytes(
                    *blake3::hash(&check.challenge).as_bytes(),
                ),
                grant_id: grant,
                epoch: roster.epoch,
                not_after: inner.not_after,
                wake: Wake::NONE,
                size_class: SizeClass::KIB_4,
                ext: Default::default(),
            })?;
            let sealed = seal_outer(
                outer.public_key(),
                store,
                header.as_bytes(),
                &encode_canonical_body(&inner)?,
                &check.seed,
            )?;
            let copy = Copy {
                header,
                enc: sealed.enc,
                ciphertext: BoundedBytes::new(sealed.ciphertext)?,
                ext: Default::default(),
            };
            check.copy = Some(CanonicalBytes::from_value(&copy)?);
            app.store().mailbox().save_mailbox_check(&check)?;
            let mut put = Put {
                copy: CanonicalBytes::from_value(&copy)?,
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            };
            let request = id()?;
            put.signature = write.sign_command(
                session.binding().exporter(),
                &request,
                FrameKind::PUT.code(),
                &put.unsigned_bytes()?,
            )?;
            session
                .put(request, &put)
                .await
                .map_err(super::fetch::FetchError::from)?;
            check.passed = 31;
            report.passed = 31;
            app.store().mailbox().save_mailbox_check(&check)?;
            // An independent client creates a fresh TLS reader, never the writer response/cache.
            let fresh = MailboxClient::new();
            let read_session = fresh
                .connect(endpoint, destination)
                .await
                .map_err(super::fetch::FetchError::from)?;
            let read = authenticate(&read_session, &slot_key, &roster, slot).await?;
            let responses = read
                .get(
                    id()?,
                    &Get {
                        ids: BoundedVec::new(vec![copy.header.decode()?.copy_id])?,
                        byte_budget: 4400,
                        ext: Default::default(),
                    },
                )
                .await
                .map_err(super::fetch::FetchError::from)?;
            let fetched = responses
                .into_iter()
                .next()
                .ok_or(InitialSetupError::Binding)?
                .map_err(super::fetch::FetchError::from)?
                .copy
                .ok_or(InitialSetupError::Binding)?
                .decode()?;
            if fetched != copy {
                return Err(InitialSetupError::Binding);
            }
            let opened = open_outer(
                &outer,
                store,
                fetched.header.as_bytes(),
                &SealedOuter {
                    enc: fetched.enc,
                    ciphertext: fetched.ciphertext.into_inner(),
                },
            )?;
            if opened.artifact() != check.challenge || opened.not_after() != inner.not_after {
                return Err(InitialSetupError::Binding);
            }
            cleanup(&read, &check, &roster).await?;
            observe_probe_cleanup(app, device, configured.pin().service_key(), &read, &roster)
                .await?;
            close_checked_source(
                app,
                root,
                device,
                &catalog,
                &session,
                &mut check,
                &mut roster,
            )
            .await?;
            check.cleanup_pending = false;
            check.passed = 63;
            check.checked_at = now;
            app.store().mailbox().save_mailbox_check(&check)?;
            report.passed = 63;
            Ok::<_, InitialSetupError>(())
        })
        .await
        .map_err(|_| super::fetch::FetchError::Deadline)?;
        client.close_from(endpoint.id());
        result
    }
    .await;
    if let Err(error) = result
        && report.reason.is_none()
    {
        report.reason = Some(reason(&error));
        if report.reason == Some("identity") {
            report.passed = 0;
        }
    }
    report
}

async fn signup_checked(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    configured: &hub_net::mailbox_catalog::ConfiguredMailbox,
    client: &MailboxClient,
    opportunity: &mut super::fetch::FetchOpportunity,
    now: u64,
    report: &mut MailboxCheckReport,
) -> Result<super::initial_setup::InitialStore, InitialSetupError> {
    let mut last = None;
    for (index, candidate) in configured.endpoints().iter().enumerate() {
        let until = super::resources::store_turn_deadline(
            opportunity.deadline(),
            configured.endpoints().len() - index,
        )?;
        let destination = configured
            .trusted_relays()
            .iter()
            .fold(hub_net::IrohEndpointAddr::new(*candidate), |addr, relay| {
                addr.with_relay_url(relay.clone())
            });
        let _trust = hub_net::trust_relays_for_attempt(
            endpoint.id(),
            *candidate,
            configured.trusted_relays().iter().cloned(),
        );
        // Work the signup must solve moves this store's turn (`SignupTurn`).
        let mut turn = super::initial_setup::SignupTurn::new(until);
        let result = async {
            let session = turn
                .within(async {
                    client
                        .connect(endpoint, destination)
                        .await
                        .map_err(|error| Box::new(super::fetch::FetchError::from(error)))
                })
                .await?;
            let reply = turn
                .within(async {
                    opportunity
                        .describe(&session, id()?)
                        .await
                        .map_err(InitialSetupError::from)
                })
                .await?;
            hub_net::mailbox_probe::verify_probe_description(
                configured.pin(),
                *session.binding().remote_endpoint(),
                &reply,
                now,
            )?;
            report.passed = 3;
            super::initial_setup::signup_on_session(
                app,
                root,
                configured,
                &session,
                opportunity,
                &mut turn,
                now,
                &mut hub_crypto::OsEntropy,
            )
            .await
        }
        .await;
        match result {
            Ok(admitted) => {
                tracing::info!(store = ?configured.pin().store_id(), "mailbox: signed up with a new store");
                return Ok(admitted);
            }
            Err(error) => {
                tracing::info!(store = ?configured.pin().store_id(), %error, "mailbox: signup with a new store failed");
                last = Some(error);
            }
        }
    }
    Err(last.unwrap_or_else(|| super::fetch::FetchError::Deadline.into()))
}

fn id() -> Result<[u8; 16], InitialSetupError> {
    let mut value = [0; 16];
    hub_crypto::OsEntropy.fill(&mut value)?;
    Ok(value)
}
async fn authenticate(
    session: &MailboxSession,
    key: &MailboxSigningKey,
    roster: &RootSlotRoster,
    slot: hub_core::mailbox::ids::SlotId,
) -> Result<AuthenticatedReader, InitialSetupError> {
    let request = id()?;
    let mut auth = Auth {
        role: AuthRole::SLOT,
        allocation: roster.allocation,
        slot,
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    auth.signature = key.sign_command(
        session.binding().exporter(),
        &request,
        FrameKind::AUTH.code(),
        &auth.unsigned_bytes()?,
    )?;
    Ok(session
        .authenticate(request, &auth)
        .await
        .map_err(super::fetch::FetchError::from)?)
}

async fn observe_probe_cleanup(
    app: &HubApp,
    device: &DeviceKeyBundle,
    service_key: hub_core::wire::Ed25519PublicKey,
    reader: &AuthenticatedReader,
    roster: &RootSlotRoster,
) -> Result<(), InitialSetupError> {
    let account = app
        .store()
        .local_identity()
        .map_err(MailboxError::from)?
        .ok_or(MailboxError::PendingAuthority)?
        .account_id();
    if app
        .store()
        .mailbox()
        .store_control(account, roster.store_id)?
        .is_none()
    {
        return Ok(());
    }
    let prepared =
        app.store()
            .mailbox()
            .prepare_slot(account, device, roster.store_id, service_key, None)?;
    let snapshot = prepared.own_grant_snapshot(app.store(), device)?;
    let key = device.derive_mailbox_slot(roster.store_id, roster.allocation)?;
    let refreshed = authenticate(
        reader.session(),
        &key,
        roster,
        slot_id(key.public_key(), roster.store_id)?,
    )
    .await?;
    prepared.observe_auth(
        app.store(),
        device,
        &snapshot,
        refreshed.authentication_reply(),
    )?;
    Ok(())
}

fn install_probe_roster(
    app: &HubApp,
    catalog: &MailboxCatalog,
    roster: &RootSlotRoster,
) -> Result<(), InitialSetupError> {
    let account = app
        .store()
        .local_identity()
        .map_err(MailboxError::from)?
        .ok_or(MailboxError::PendingAuthority)?
        .account_id();
    let Some(current) = app
        .store()
        .mailbox()
        .store_control(account, roster.store_id)?
    else {
        return Ok(());
    };
    let exact = CanonicalBytes::from_value(roster)?;
    if current.roster == exact {
        return Ok(());
    }
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let mut rosters = state.rosters.into_inner();
    rosters.retain(|value| {
        value
            .decode()
            .map_or(true, |value| value.store_id != roster.store_id)
    });
    rosters.push(exact);
    rosters.sort_by_key(|value| value.decode().map(|roster| roster.store_id).ok());
    state.rosters = BoundedVec::new(rosters)?;
    state.publisher_revision = state
        .publisher_revision
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    install_state(app, state, catalog, &[])
}

async fn close_checked_source(
    app: &HubApp,
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
    catalog: &MailboxCatalog,
    session: &MailboxSession,
    check: &mut ClientMailboxCheck,
    roster: &mut RootSlotRoster,
) -> Result<(), InitialSetupError> {
    if !check.restore_closed {
        return Ok(());
    }
    if roster.ext.closed != Some(true) {
        roster.revision = roster
            .revision
            .checked_add(1)
            .ok_or(InitialSetupError::Binding)?;
        roster.ext.closed = Some(true);
        roster.ext.provisional = Some(false);
        *roster = root
            .mailbox_root(roster.store_id)?
            .recovery_signing()
            .sign_root_slot_roster(
                catalog
                    .pin(roster.store_id)
                    .ok_or(InitialSetupError::Binding)?
                    .service_key(),
                roster.clone(),
            )?;
    }
    check.roster = Some(CanonicalBytes::from_value(roster)?);
    app.store().mailbox().save_mailbox_check(check)?;
    let request_id = id()?;
    let key = device.derive_mailbox_slot(roster.store_id, roster.allocation)?;
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(roster)?,
        actor_slot: check.probe_slot,
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = key.sign_command(
        session.binding().exporter(),
        &request_id,
        FrameKind::SLOT_SET.code(),
        &request.unsigned_bytes()?,
    )?;
    let reply = session
        .slot_set(request_id, &request)
        .await
        .map_err(super::fetch::FetchError::from)?;
    if reply.state == hub_core::mailbox::replies::ControlState::FENCED {
        return Err(MailboxError::PendingAuthority.into());
    }
    install_probe_roster(app, catalog, roster)?;
    check.restore_closed = false;
    Ok(())
}
fn grant_update(
    check: &ClientMailboxCheck,
    roster: &RootSlotRoster,
    state: GrantState,
    revision: u32,
) -> Result<CanonicalBytes<GrantUpdate, 219>, InitialSetupError> {
    let id = hub_core::mailbox::allocation_binding::grant_id(roster.allocation, &check.grant_tag)
        .map_err(|_| InitialSetupError::Binding)?;
    let key = MailboxSigningKey::from_seed(check.write_seed.into());
    Ok(CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id,
        payload: BoundedBytes::new(encode_canonical_body(&Grant {
            id,
            write_key: key.public_key().into_bytes(),
            revision,
            max_items: 1,
            max_bytes: 8192,
            message_wakes_per_hour: 0,
            call_wakes_per_hour: 0,
            state,
            ext: hub_core::mailbox::grants::GrantExtensions {
                probe_slot: Some(check.probe_slot),
                ..Default::default()
            },
        })?)?,
        ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(
            check.grant_tag,
        ),
    })?)
}
async fn cleanup(
    reader: &AuthenticatedReader,
    check: &ClientMailboxCheck,
    roster: &RootSlotRoster,
) -> Result<(), InitialSetupError> {
    if let Some(copy) = &check.copy {
        reader
            .ack(
                id()?,
                &Ack {
                    entries: BoundedVec::new(vec![CanonicalBytes::from_value(&AckEntry {
                        copy_id: copy.decode()?.header.decode()?.copy_id,
                        disposition: AckDisposition::REJECTED,
                        ext: Default::default(),
                    })?])?,
                    ext: Default::default(),
                },
            )
            .await
            .map_err(super::fetch::FetchError::from)?;
    }
    let reply = reader
        .grant_batch(
            id()?,
            &GrantBatch {
                grants: BoundedVec::new(vec![grant_update(
                    check,
                    roster,
                    GrantState::REVOKED,
                    2,
                )?])?,
                ext: Default::default(),
            },
        )
        .await
        .map_err(super::fetch::FetchError::from)?;
    if reply.results.as_slice().iter().any(|result| {
        result.decode().map_or(true, |result| {
            result.state != hub_core::mailbox::inbox::GrantResultState::APPLIED
                && !(result.state == hub_core::mailbox::inbox::GrantResultState::STALE
                    && result.revision == 2)
        })
    }) {
        return Err(InitialSetupError::Binding);
    }
    Ok(())
}
fn reason(error: &InitialSetupError) -> &'static str {
    if let InitialSetupError::Fetch(error) = error
        && let super::fetch::FetchError::Client(hub_net::protocols::mailbox::ClientError::Refused {
            code,
            ..
        }) = error.as_ref()
    {
        if *code == hub_core::mailbox::error::ACCOUNT_NOT_ALLOWED {
            return "account_not_allowed";
        }
        if *code == hub_core::mailbox::error::STORE_FULL || *code == hub_core::mailbox::error::QUOTA
        {
            return "full";
        }
    }
    if matches!(error, InitialSetupError::Description(_)) {
        "identity"
    } else {
        "check_failed"
    }
}

/// Records fresh typed consent only after every check passed on this main device.
pub fn confirm_mailbox_change(
    app: &HubApp,
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
    catalog: &MailboxCatalog,
    providers: &[StoreId],
    phrase: &str,
    language: &str,
    now: u64,
) -> MailboxResult<()> {
    let expected = match language {
        "en" => CONFIRM_EN,
        "tr" => CONFIRM_TR,
        _ => return Err(MailboxError::InvalidInput("confirmation language")),
    };
    if phrase != expected {
        return Err(MailboxError::InvalidInput(
            "typed mailbox confirmation required",
        ));
    }
    let source = generation(app, root, device)?;
    let checks = app.store().mailbox().require_mailbox_checks(
        root.root().account_id(),
        device.device_id(),
        providers,
        selection_fingerprint(catalog, providers),
        source,
        now,
        false,
    )?;
    for mut check in checks {
        check.confirmed = true;
        app.store().mailbox().save_mailbox_check(&check)?;
    }
    Ok(())
}

/// Stages only the checked roster and the usual independent device enrollment proofs.
/// This requires fresh typed consent; friends still see the previous receiving routes.
pub fn prepare_confirmed_change(
    app: &HubApp,
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
    catalog: &MailboxCatalog,
    providers: &[StoreId],
    phrase: &str,
    language: &str,
    now: u64,
) -> Result<(), InitialSetupError> {
    confirm_mailbox_change(app, root, device, catalog, providers, phrase, language, now)?;
    let account = root.root().account_id();
    let source = generation(app, root, device)?;
    let checks = app.store().mailbox().require_mailbox_checks(
        account,
        device.device_id(),
        providers,
        selection_fingerprint(catalog, providers),
        source,
        now,
        true,
    )?;
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let mut rosters = state.rosters.into_inner();
    for check in &checks {
        let checked = check.roster.as_ref().ok_or(InitialSetupError::Binding)?;
        rosters.retain(|row| {
            row.decode()
                .map_or(true, |roster| roster.store_id != check.store)
        });
        rosters.push(checked.clone());
    }
    rosters.sort_by_key(|row| row.decode().map(|roster| roster.store_id).ok());
    state.rosters = BoundedVec::new(rosters)?;
    state.publisher_revision = state
        .publisher_revision
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    install_state(app, state, catalog, &[])?;
    for check in checks {
        let pending = check
            .admission
            .ok_or(InitialSetupError::Binding)?
            .decode()?;
        let admitted = super::initial_setup::InitialStore::from_pending(
            root,
            catalog.pin(check.store).ok_or(InitialSetupError::Binding)?,
            &pending,
            now,
        )?;
        super::enrollment::stage_admission(app, device, &admitted)?;
    }
    Ok(())
}

fn install_state(
    app: &HubApp,
    state: hub_core::mailbox::sync_types::MailboxSyncState,
    catalog: &MailboxCatalog,
    jobs: &[hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate],
) -> Result<(), InitialSetupError> {
    let account = state.account;
    let authority = app
        .store()
        .mailbox()
        .load_control_authority(account, account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let authority = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)?;
    let image = app
        .store()
        .mailbox()
        .prepare_control_image(account, state, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })?;
    app.store()
        .install_mailbox_with_updates(authority, Some(image), jobs)?;
    app.signal_mailbox_work(account);
    app.notify_account_state_changed(account);
    app.wake_account_sync_from_sibling(account);
    Ok(())
}

pub(in crate::mailbox) async fn resume(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    now: u64,
) -> Result<(), InitialSetupError> {
    let account = root.root().account_id();
    let source = generation(app, root, device)?;
    let catalog = app.mailbox_catalog()?;
    let providers = app.mailbox_providers()?;
    let selection = selection_fingerprint(&catalog, &providers);
    let manifest = app
        .current_manifest_authority(account)
        .map_err(|_| InitialSetupError::Binding)?;
    for provider in &providers {
        let roster = app
            .store()
            .mailbox()
            .store_control(account, *provider)?
            .ok_or(MailboxError::PendingAuthority)?
            .roster
            .decode()?;
        if roster.slots.len() < manifest.manifest().id_body.active_devices.len()
            && !app
                .store()
                .mailbox()
                .pending_store_enrollments(account)?
                .iter()
                .any(|pending| pending.store == *provider)
        {
            let check = app
                .store()
                .mailbox()
                .mailbox_check(account, *provider)?
                .ok_or(MailboxError::PendingAuthority)?;
            let pending = check
                .admission
                .ok_or(InitialSetupError::Binding)?
                .decode()?;
            let admitted = super::initial_setup::InitialStore::from_pending(
                root,
                catalog.pin(*provider).ok_or(InitialSetupError::Binding)?,
                &pending,
                now,
            )?;
            super::enrollment::stage_admission(app, device, &admitted)?;
            return Ok(());
        }
    }
    for provider in &providers {
        let check = app
            .store()
            .mailbox()
            .mailbox_check(account, *provider)?
            .ok_or(MailboxError::PendingAuthority)?;
        if !check.confirmed
            || check.selection != selection
            || check.source_generation != source
            || check.device != device.device_id()
        {
            return Err(InitialSetupError::Binding);
        }
    }
    for pending in app.store().mailbox().pending_store_enrollments(account)? {
        if providers.contains(&pending.store)
            && !super::enrollment::complete::complete_staged(app, root, pending.store, now)?
        {
            return Ok(());
        }
    }
    // A fresh real-path check is the immediate publication barrier, even after a restart/device wait.
    for provider in &providers {
        let report = check_provider(
            app,
            root,
            endpoint,
            device,
            Arc::clone(&catalog),
            &providers,
            *provider,
            hub_core::time::unix_now_ms_saturating(),
            true,
        )
        .await;
        if report.reason == Some("check_too_soon") {
            return Err(MailboxError::PendingAuthority.into());
        }
        if report.passed != 63 || report.reason.is_some() {
            return Err(MailboxError::PendingAuthority.into());
        }
    }
    app.store().mailbox().require_mailbox_checks(
        account,
        device.device_id(),
        &providers,
        selection,
        source,
        hub_core::time::unix_now_ms_saturating(),
        true,
    )?;
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let owner = app
        .store()
        .mailbox()
        .current_control_image(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let preserved = MailboxSecret::from_bytes(owner.row().authority_mrs.into());
    let mut routes = Vec::new();
    for provider in &providers {
        let check = app
            .store()
            .mailbox()
            .mailbox_check(account, *provider)?
            .ok_or(MailboxError::PendingAuthority)?;
        routes.push(super::discovery_binding::DiscoverySource {
            introduction: check
                .admission
                .ok_or(InitialSetupError::Binding)?
                .decode()?
                .introduction,
            ext: Default::default(),
        });
    }
    super::enrollment::complete::rebind_discovery(root, &mut state, routes, Some(&preserved))?;
    state.publisher_revision = state
        .publisher_revision
        .checked_add(1)
        .ok_or(InitialSetupError::Binding)?;
    let mut rosters = Vec::new();
    for exact in state.rosters.as_slice() {
        let mut roster = exact.decode()?;
        let closed = !providers.contains(&roster.store_id);
        if roster.ext.closed.unwrap_or(false) != closed || roster.ext.provisional == Some(true) {
            roster.revision = roster
                .revision
                .checked_add(1)
                .ok_or(InitialSetupError::Binding)?;
            roster.ext.closed = Some(closed);
            roster.ext.provisional = Some(false);
            roster = root
                .mailbox_root(roster.store_id)?
                .recovery_signing()
                .sign_root_slot_roster(
                    catalog
                        .pin(roster.store_id)
                        .ok_or(InitialSetupError::Binding)?
                        .service_key(),
                    roster,
                )?;
        }
        rosters.push(CanonicalBytes::from_value(&roster)?);
    }
    state.rosters = BoundedVec::new(rosters)?;
    let view = app
        .store()
        .account_views()
        .current_view(account)
        .map_err(|_| MailboxError::PendingAuthority)?;
    let mut jobs = Vec::new();
    if let Some(view) = view {
        // MC-1: only a contact with a ticket this device can send through gets a job. MC-6: a
        // request this account sent and is still pending learns the new stores too; an
        // incoming request nobody answered gets no job and no grant (an acceptance issues it).
        for contact in view
            .contacts()
            .filter(|contact| switch_informs(contact, account))
        {
            if app
                .store()
                .account_block(account, contact.peer_account)
                .map_err(MailboxError::from)?
                .is_some()
            {
                continue;
            }
            // MC-6: a pending request this account sent carries no peer ticket; its update is a
            // fresh request with a new reply ticket, not a provider update over that ticket.
            if !pending_sent_request(contact, account)
                && !ticket_is_present(
                    app.store()
                        .mailbox()
                        .load_ticket(account, contact.peer_account),
                )?
            {
                continue;
            }
            let mut logical = [0; 16];
            let mut seed = [0; 32];
            hub_crypto::OsEntropy.fill(&mut logical)?;
            hub_crypto::OsEntropy.fill(&mut seed)?;
            jobs.push(
                hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate {
                    account,
                    peer: contact.peer_account,
                    generation: state.authority_epoch,
                    logical: hub_core::ids::DeliveryId::from_bytes(logical),
                    seed,
                    created_at: now,
                    staged: false,
                    ext: Default::default(),
                },
            );
        }
    }
    prepare_all_friend_grants(&mut state, &providers, &jobs)?;
    install_state(app, state, &catalog, &jobs)
}

/// Whether a current ticket exists. A storage failure is not an absent ticket: it is returned
/// so the queued update is retried instead of being discarded.
fn ticket_is_present(ticket: MailboxResult<Option<TicketState>>) -> MailboxResult<bool> {
    ticket.map(|ticket| ticket.is_some())
}

/// Whether a provider switch tells `contact` of `account`'s new stores: an accepted contact,
/// or a pending request `account` itself sent (MC-6, B2).
fn switch_informs(
    contact: &hub_core::view::ContactView,
    account: hub_core::ids::AccountId,
) -> bool {
    contact.state == hub_core::wire::ContactState::ACCEPTED
        || pending_sent_request(contact, account)
}

/// MC-6: a pending request whose requested event this account authored. It has no peer ticket,
/// so only re-sending the request with a new reply ticket can move the peer's acceptance.
fn pending_sent_request(
    contact: &hub_core::view::ContactView,
    account: hub_core::ids::AccountId,
) -> bool {
    contact.state == hub_core::wire::ContactState::PENDING
        && contact
            .requested
            .as_ref()
            .is_some_and(|node| node.event_account == account)
}

fn prepare_all_friend_grants(
    state: &mut hub_core::mailbox::sync_types::MailboxSyncState,
    providers: &[StoreId],
    jobs: &[hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate],
) -> Result<(), InitialSetupError> {
    use hub_core::mailbox::grants::StoreGrantState;
    let secret = MailboxSecret::from_bytes(state.mrs.into());
    let mut ledgers = state.grants.as_slice().to_vec();
    for provider in providers {
        let roster = state
            .rosters
            .as_slice()
            .iter()
            .map(|roster| roster.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|roster| roster.store_id == *provider)
            .ok_or(InitialSetupError::Binding)?;
        let plan = roster.plan.decode()?;
        let current = ledgers
            .iter()
            .find(|ledger| {
                ledger
                    .decode()
                    .is_ok_and(|ledger| ledger.store_id == *provider)
            })
            .map(|ledger| ledger.decode())
            .transpose()?
            .unwrap_or(StoreGrantState {
                store_id: *provider,
                updates: BoundedVec::new(Vec::new())?,
                ext: Default::default(),
            });
        let decisions=current.updates.as_slice().iter().map(|value|{let update=value.decode()?;Ok(((update.kind,update.id),value.clone()))})
            .collect::<Result<std::collections::BTreeMap<_,_>,hub_core::codec::CanonicalWireError>>()?;
        let mut additions = Vec::new();
        for job in jobs {
            let id = secret.grant_id(*provider, roster.allocation, job.peer)?;
            let old = decisions
                .get(&(GrantKind::WRITE, id))
                .map(|value| value.decode())
                .transpose()?;
            let prior = old
                .as_ref()
                .map(|old| hub_core::codec::decode_canonical_body::<Grant>(old.payload.as_slice()))
                .transpose()?;
            if prior
                .as_ref()
                .is_some_and(|grant| grant.state == GrantState::ACTIVE)
            {
                continue;
            }
            let (max_items, max_bytes) =
                super::tickets::contact_grant_share(&plan).ok_or(InitialSetupError::Binding)?;
            let mut grant = prior.unwrap_or(Grant {
                id,
                write_key: [0; 32],
                revision: 0,
                max_items,
                max_bytes,
                message_wakes_per_hour: super::tickets::CONTACT_MESSAGE_WAKES_PER_HOUR,
                call_wakes_per_hour: super::tickets::CONTACT_CALL_WAKES_PER_HOUR,
                state: GrantState::REVOKED,
                ext: Default::default(),
            });
            grant.state = GrantState::ACTIVE;
            grant.revision = grant
                .revision
                .checked_add(1)
                .ok_or(InitialSetupError::Binding)?;
            grant.write_key = secret
                .grant_write_key(*provider, job.peer, grant.revision)?
                .public_key()
                .into_bytes();
            let tag = *secret.grant_tag(*provider, job.peer)?;
            additions.push(CanonicalBytes::from_value(&GrantUpdate {
                kind: GrantKind::WRITE,
                id,
                payload: BoundedBytes::new(encode_canonical_body(&grant)?)?,
                ext: old.map_or_else(
                    || hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(tag),
                    |old| old.ext,
                ),
            })?);
        }
        let merged = hub_core::mailbox::grant_merge::merge_pending_grant_updates(
            &current, *provider, &additions,
        )
        .map_err(|_| InitialSetupError::Binding)?;
        ledgers.retain(|ledger| {
            ledger
                .decode()
                .map_or(true, |ledger| ledger.store_id != *provider)
        });
        ledgers.push(CanonicalBytes::from_value(&merged)?);
    }
    ledgers.sort_by_key(|ledger| ledger.decode().map(|ledger| ledger.store_id).ok());
    state.grants = BoundedVec::new(ledgers)?;
    Ok(())
}

pub(in crate::mailbox) fn stage_friend_update(
    app: &HubApp,
    device: &DeviceKeyBundle,
    now: u64,
) -> Result<(), super::tickets::TicketIssueError> {
    let Some(identity) = app.store().local_identity().map_err(MailboxError::from)? else {
        return Ok(());
    };
    let account = identity.account_id();
    let Some(job) = app.store().mailbox().next_mailbox_update(account)? else {
        return Ok(());
    };
    #[cfg(test)]
    DISCOVERY_CHECKS.with(|count| count.set(count.get() + 1));
    if !app
        .store()
        .mailbox()
        .discovery_publication_confirmed(account)?
    {
        return Ok(());
    }
    if app
        .store()
        .account_block(account, job.peer)
        .map_err(MailboxError::from)?
        .is_some()
    {
        app.store().mailbox().discard_mailbox_update(&job)?;
        return Ok(());
    }
    if !app
        .store()
        .mailbox()
        .mailbox_update_ready(account, job.generation, now)?
    {
        return Ok(());
    }
    let current = app
        .store()
        .mailbox()
        .current_control_image(account)?
        .ok_or(MailboxError::PendingAuthority)?
        .row()
        .authority_epoch;
    if job.generation != current {
        app.store().mailbox().discard_mailbox_update(&job)?;
        return Ok(());
    }
    if first_update_check_needed(app, account, device, now)? {
        // MC-4: the provider check runs in the foreground setup; until it passes the queue
        // waits at the retry pace (30 s), not the 250 ms staging pace.
        app.signal_mailbox_work(account);
        return Err(MailboxError::PendingAuthority.into());
    }
    let catalog = app.mailbox_catalog()?;
    // MC-1: what every job needs is checked first, so a failure past it belongs to this peer.
    super::codes::own_discovery(app.store(), account, "", |store| {
        catalog.pin(store).map(|pin| pin.service_key())
    })?;
    // MC-6: re-send the still-pending request with a reply ticket naming the new stores. This
    // is the request's own grant path (`prepare_reply_grants(true)`), not a provider update.
    if pending_sent_request_for(app, account, job.peer)? {
        if let Err(error) = renew_pending_request(app, device, account, job.peer, now) {
            return skip_peer_update(app, &job, error);
        }
        app.store().mailbox().discard_mailbox_update(&job)?;
        return Ok(());
    }
    let before = app.store().mailbox().own_control_revision(account)?;
    let grants = super::tickets::prepare_reply_grants(
        false,
        app.store(),
        account,
        job.peer,
        device,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    );
    if before != app.store().mailbox().own_control_revision(account)? {
        app.notify_account_state_changed(account);
    }
    if let Err(error) = grants {
        return skip_peer_update(app, &job, error);
    }
    for provider in app.mailbox_providers()? {
        let pin = catalog
            .pin(provider)
            .ok_or(MailboxError::PendingAuthority)?;
        let prepared = app.store().mailbox().prepare_slot(
            account,
            device,
            provider,
            pin.service_key(),
            None,
        )?;
        let digest = prepared.own_grant_snapshot(app.store(), device)?.digest();
        if app
            .store()
            .mailbox()
            .store_control(account, provider)?
            .is_none_or(|row| !row.ready || row.grant_digest != digest)
        {
            app.wake_mailbox_receive(account, crate::MailboxPollTrigger::ConfigurationChanged);
            return Ok(());
        }
    }
    let certificate = app
        .store()
        .mailbox()
        .preferred_device_certificate(account, device.device_id())?
        .ok_or(MailboxError::PendingAuthority)?
        .decode()?;
    if !ticket_is_present(app.store().mailbox().load_ticket(account, job.peer))? {
        tracing::debug!("mailbox friend update skipped: the contact has no usable ticket");
        app.store().mailbox().discard_mailbox_update(&job)?;
        return Ok(());
    }
    let draft = (|| -> Result<_, super::tickets::TicketIssueError> {
        let exchange = super::tickets::compose_exchange(
            app.store(),
            account,
            job.peer,
            job.logical,
            device,
            &certificate,
            |store| catalog.pin(store).map(|pin| pin.service_key()),
        )?;
        let ticket = app
            .store()
            .mailbox()
            .load_ticket(account, job.peer)?
            .ok_or(MailboxError::PendingAuthority)?;
        Ok(
            hub_store::mailbox::send_intent::CompactSend::provider_update(
                &exchange,
                job.created_at,
                job.seed,
                &ticket.stores()?,
                job.generation,
            )?,
        )
    })();
    let draft = match draft {
        Ok(draft) => draft,
        Err(error) => return skip_peer_update(app, &job, error),
    };
    app.store()
        .mailbox()
        .stage_mailbox_update(&job, &draft, now)?;
    Ok(())
}

/// Whether `peer` is a pending request this account sent, read from the current projection.
fn pending_sent_request_for(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
) -> Result<bool, super::tickets::TicketIssueError> {
    let view = app.current_view(account).map_err(|_| {
        super::tickets::TicketIssueError::Repository(MailboxError::PendingAuthority)
    })?;
    Ok(view
        .contact(peer)
        .is_some_and(|contact| pending_sent_request(contact, account)))
}

/// MC-6: withdraws the pending request and authors it again with the current reply ticket, so
/// the peer's acceptance lands on the stores this device now uses. Nothing is renewed when the
/// pending request belongs to another device: only its creator may replace the frozen intent.
fn renew_pending_request(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    now: u64,
) -> Result<(), super::tickets::TicketIssueError> {
    use hub_core::{friend::FriendDisplayName, mailbox::request::RequestPlain};
    let view = app.current_view(account).map_err(|_| {
        super::tickets::TicketIssueError::Repository(MailboxError::PendingAuthority)
    })?;
    let Some(contact) = view.contact(peer) else {
        return Ok(());
    };
    if !pending_sent_request(contact, account) {
        return Ok(());
    }
    let node = contact
        .requested
        .as_ref()
        .ok_or(super::tickets::TicketIssueError::Repository(
            MailboxError::PendingAuthority,
        ))?
        .event_id;
    let request = app
        .store()
        .relationships()
        .requested_node(account, peer, node)
        .map_err(|_| super::tickets::TicketIssueError::Repository(MailboxError::StateChanged))?
        .ok_or(super::tickets::TicketIssueError::Repository(
            MailboxError::PendingAuthority,
        ))?;
    let request: RequestPlain = request.decode()?;
    let old_id = request.request_id;
    let name = std::str::from_utf8(request.name.as_slice())
        .ok()
        .and_then(|name| FriendDisplayName::new(name.to_owned()).ok())
        .ok_or(super::tickets::TicketIssueError::Bound)?;
    let local = app
        .prepared_local_hub_card(now)
        .map_err(|_| super::tickets::TicketIssueError::Repository(MailboxError::StateChanged))?
        .ok_or(super::tickets::TicketIssueError::Repository(
            MailboxError::PendingAuthority,
        ))?;
    let peer_card = app
        .store()
        .hub_cards()
        .current(peer)
        .map_err(|_| super::tickets::TicketIssueError::Repository(MailboxError::StateChanged))?
        .and_then(|snapshot| {
            snapshot
                .cards()
                .iter()
                .find(|card| card.unsigned.account_id == peer)
                .cloned()
        })
        .ok_or(super::tickets::TicketIssueError::Repository(
            MailboxError::PendingAuthority,
        ))?;
    let authority = app
        .current_manifest_authority(account)
        .map_err(|_| super::tickets::TicketIssueError::Repository(MailboxError::StateChanged))?;
    let authored = app
        .friend_authoring()
        .request_with_work(
            device,
            authority,
            local.card(),
            &peer_card,
            name,
            None,
            true,
            now,
            &mut hub_crypto::OsEntropy,
        )
        .map_err(|error| match error {
            crate::AcceptFriendRequestError::RequestOwnedBySibling => {
                super::tickets::TicketIssueError::Repository(MailboxError::InvalidInput(
                    "pending request belongs to another device",
                ))
            }
            _ => super::tickets::TicketIssueError::Repository(MailboxError::StateChanged),
        })?;
    if *authored.request_id.as_bytes() == old_id {
        // No route to withdraw reached the peer; keep the job until the request can be replaced.
        return Err(super::tickets::TicketIssueError::Repository(
            MailboxError::StateChanged,
        ));
    }
    Ok(())
}

/// MC-1: a job that fails for its own peer (a revoked grant, a ticket that no longer verifies)
/// leaves the queue, so the next friend's update is not held behind it forever. Every other
/// failure, including local authority, capacity and crypto failures, keeps the job for the next
/// pass: discarding it would drop the peer's new-store notification for good.
fn skip_peer_update(
    app: &HubApp,
    job: &hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate,
    error: super::tickets::TicketIssueError,
) -> Result<(), super::tickets::TicketIssueError> {
    if !peer_specific_failure(&error) {
        return Err(error);
    }
    tracing::debug!(%error, "mailbox friend update skipped for its peer");
    app.store().mailbox().discard_mailbox_update(job)?;
    Ok(())
}

/// Whether `error` can only be fixed by new evidence from the peer: a ticket that cannot be
/// composed or no longer verifies, or a reply grant this account explicitly revoked (only its
/// own request action may reactivate it). Nothing local repairs these for this job.
fn peer_specific_failure(error: &super::tickets::TicketIssueError) -> bool {
    matches!(
        error,
        super::tickets::TicketIssueError::Bound
            | super::tickets::TicketIssueError::Canonical(_)
            | super::tickets::TicketIssueError::Repository(MailboxError::InvalidInput(_))
    )
}

pub(in crate::mailbox) fn first_update_check_needed(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    now: u64,
) -> MailboxResult<bool> {
    let pending = app.store().mailbox().next_mailbox_update(account)?;
    let owner = app
        .store()
        .mailbox()
        .current_control_image(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let generation = owner.row().authority_epoch;
    if pending.is_none_or(|job| job.generation != generation)
        && !app
            .store()
            .mailbox()
            .mailbox_updates_staged(account, generation)?
    {
        return Ok(false);
    }
    if app
        .store()
        .mailbox()
        .mailbox_updates_started(account, generation)?
    {
        return Ok(false);
    }
    if !app
        .store()
        .mailbox()
        .discovery_publication_confirmed(account)?
    {
        return Ok(false);
    }
    let catalog = app.mailbox_catalog()?;
    for provider in app.mailbox_providers()? {
        let prepared = app.store().mailbox().prepare_slot(
            account,
            device,
            provider,
            catalog
                .pin(provider)
                .ok_or(MailboxError::PendingAuthority)?
                .service_key(),
            None,
        )?;
        let digest = prepared.own_grant_snapshot(app.store(), device)?.digest();
        if app
            .store()
            .mailbox()
            .store_control(account, provider)?
            .is_none_or(|control| !control.ready || control.grant_digest != digest)
        {
            return Ok(false);
        }
    }
    for provider in app.mailbox_providers()? {
        let check = app
            .store()
            .mailbox()
            .mailbox_check(account, provider)?
            .ok_or(MailboxError::PendingAuthority)?;
        if !check.confirmed
            || check.passed != 63
            || check.cleanup_pending
            || now.saturating_sub(check.checked_at) > 120_000
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in crate::mailbox) async fn refresh_before_first_update(
    app: &HubApp,
    root: &RootVaultSession,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
    now: u64,
) -> Result<(), InitialSetupError> {
    if !first_update_check_needed(app, root.root().account_id(), device, now)? {
        return Ok(());
    }
    let catalog = app.mailbox_catalog()?;
    let providers = app.mailbox_providers()?;
    for provider in &providers {
        let report = check_provider(
            app,
            root,
            endpoint,
            device,
            Arc::clone(&catalog),
            &providers,
            *provider,
            hub_core::time::unix_now_ms_saturating(),
            true,
        )
        .await;
        if report.passed != 63 || report.reason.is_some() {
            return Err(MailboxError::PendingAuthority.into());
        }
    }
    Ok(())
}

use std::sync::Arc;

use hub_core::time::unix_now_ms_saturating;
use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId},
    manifest::{DeviceManifest, ManifestGovernanceProof},
    manifest_refresh::ManifestRefreshRequestUnsigned,
    wire::{ContactState, ManifestRefreshRequestNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_net::{IrohEndpoint, IrohEndpointAddr, ManifestRefreshClient};
use hub_viewbase::validate_complete_governance;

use super::{
    ManifestRefreshNetworkError, RESPONSE_PAGE_RECORDS, acquire_manifest_refresh_blocking_permit,
    active_device,
};
use crate::{
    AcceptedContactManifestRefreshReport, HubApp, ManifestRefreshConnection,
    SameAccountManifestRefreshReport, rebuild::load_governance,
};

pub struct ManifestRefreshUseCases {
    app: Arc<HubApp>,
    client: ManifestRefreshClient,
}

impl ManifestRefreshUseCases {
    pub(crate) fn new(app: Arc<HubApp>) -> Self {
        Self {
            app,
            client: ManifestRefreshClient::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn refresh_same_account<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        account_id: AccountId,
        local_device: &DeviceKeyBundle,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        entropy: &mut E,
    ) -> Result<SameAccountManifestRefreshReport, ManifestRefreshNetworkError> {
        let (connection, request, pages) = self
            .fetch_same_account(
                endpoint,
                destination,
                account_id,
                local_device,
                responder_device_id,
                responder_device_generation,
                entropy,
            )
            .await?;
        let app = Arc::clone(&self.app);
        let permit = acquire_manifest_refresh_blocking_permit().await?;
        let now_ms = unix_now_ms_saturating();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            app.adopt_same_account_manifest_refresh(connection, &request, &pages, now_ms)
                .map_err(ManifestRefreshNetworkError::from)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)?
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn fetch_same_account<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        account_id: AccountId,
        local_device: &DeviceKeyBundle,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        entropy: &mut E,
    ) -> Result<
        (
            ManifestRefreshConnection,
            hub_core::manifest_refresh::ManifestRefreshRequest,
            Vec<hub_core::manifest_refresh::ManifestRefreshPage>,
        ),
        ManifestRefreshNetworkError,
    > {
        let local_endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        let destination_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        let requester_device_id = local_device.device_id();
        let requester_device_generation = local_device.generation();
        let requester_signing_key = local_device.signing_key().public_key();
        let requester_encryption_key = local_device.encryption_key().public_key();
        let app = Arc::clone(&self.app);
        let permit = acquire_manifest_refresh_blocking_permit().await?;
        let manifest = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let loaded = load_governance(app.store(), account_id)?;
            let complete = validate_complete_governance(account_id, &loaded.operations)?;
            if complete.reduction().governance_heads != loaded.frontier {
                return Err(ManifestRefreshNetworkError::Unavailable);
            }
            let manifest = complete.authority_snapshot()?.manifest().clone();
            let requester =
                active_device(&manifest, requester_device_id, requester_device_generation)?;
            let responder =
                active_device(&manifest, responder_device_id, responder_device_generation)?;
            if requester.signing_public_key != requester_signing_key
                || requester.encryption_public_key != requester_encryption_key
                || requester.iroh_endpoint_id != local_endpoint_id
                || responder.iroh_endpoint_id != destination_id
            {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
            Ok(manifest)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)??;
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let request =
            local_device.sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                requester_account: account_id,
                requester_device_id: local_device.device_id(),
                requester_device_generation: local_device.generation(),
                requester_manifest_id: manifest.manifest_id,
                initiator_endpoint_id: local_endpoint_id,
                responder_account: account_id,
                responder_device_id,
                responder_device_generation,
                responder_endpoint_id: destination_id,
                request_nonce: ManifestRefreshRequestNonce::from_bytes(nonce),
                limit: RESPONSE_PAGE_RECORDS,
            })?;
        let response = self.client.fetch(endpoint, destination, &request).await?;
        let (authenticated_peer, pages) = response.into_parts();
        let connection = ManifestRefreshConnection::new(local_endpoint_id, authenticated_peer);
        Ok((connection, request, pages))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn refresh_accepted_contact<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_account: AccountId,
        local_device: &DeviceKeyBundle,
        peer_account: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        entropy: &mut E,
    ) -> Result<AcceptedContactManifestRefreshReport, ManifestRefreshNetworkError> {
        let app = Arc::clone(&self.app);
        let permit = acquire_manifest_refresh_blocking_permit().await?;
        let baseline = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            require_accepted_contact(&app, local_account, peer_account)?;
            let (snapshot, guard) = app
                .store()
                .peer_governance()
                .snapshot_with_guard(local_account, peer_account)
                .map_err(|error| {
                    ManifestRefreshNetworkError::RecipientCandidates(Box::new(
                        crate::DeliveryRetryError::PeerDestination(error.into()),
                    ))
                })?;
            let snapshot = snapshot.ok_or(ManifestRefreshNetworkError::Unavailable)?;
            if snapshot.frontier.refresh_required {
                return Err(ManifestRefreshNetworkError::Unavailable);
            }
            let baseline = guard
                .current_manifest()
                .cloned()
                .ok_or(ManifestRefreshNetworkError::Unavailable)?;
            let mut catalog = hub_viewbase::ManifestCatalog::new();
            catalog.validate_and_insert(&baseline, &snapshot.operations)?;
            let validated = catalog
                .validated_manifest(baseline.manifest_id)
                .ok_or(ManifestRefreshNetworkError::Unavailable)?;
            app.store().manifests().put_trusted(&validated)?;
            // A closure evicted since the snapshot leaves nothing holding the peer.
            app.store()
                .release_peer_manifests_if_unheld(baseline.id_body.account_id)
                .map_err(|_| ManifestRefreshNetworkError::Unavailable)?;
            Ok::<_, ManifestRefreshNetworkError>(baseline)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)??;
        self.refresh_accepted_contact_from_manifest(
            endpoint,
            destination,
            local_account,
            local_device,
            peer_account,
            responder_device_id,
            responder_device_generation,
            baseline,
            entropy,
        )
        .await
    }

    /// One accepted-contact trigger tries every current active device, those with a live
    /// link and then the freshest routes first; the armed route's device alone only when
    /// no current device list exists. One frozen current-root baseline is used for the
    /// whole attempt; availability metadata never changes authority.
    pub(crate) async fn refresh_accepted_contact_any_device<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        local: AccountId,
        device: &DeviceKeyBundle,
        peer: AccountId,
        preferred: Option<(DeviceId, u32, IrohEndpointAddr)>,
        entropy: &mut E,
    ) -> Result<AcceptedContactManifestRefreshReport, ManifestRefreshNetworkError> {
        require_accepted_contact(&self.app, local, peer)?;
        let baseline_selector = preferred
            .as_ref()
            .map(|(device_id, generation, _)| (*device_id, *generation));
        let app = Arc::clone(&self.app);
        let permit = acquire_manifest_refresh_blocking_permit().await?;
        let baseline = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            require_accepted_contact(&app, local, peer)?;
            let (snapshot, guard) = app
                .store()
                .peer_governance()
                .snapshot_with_guard(local, peer)
                .map_err(|error| {
                    ManifestRefreshNetworkError::RecipientCandidates(Box::new(
                        crate::DeliveryRetryError::PeerDestination(error.into()),
                    ))
                })?;
            let snapshot = snapshot.ok_or(ManifestRefreshNetworkError::Unavailable)?;
            let (baseline, baseline_operations) = if snapshot.frontier.refresh_required {
                let cached = app
                    .store()
                    .hub_cards()
                    .current(peer)?
                    .ok_or(ManifestRefreshNetworkError::Unavailable)?;
                let card = baseline_selector
                    .and_then(|(device_id, generation)| {
                        cached.cards().iter().find(|card| {
                            card.unsigned.signer_device_id == device_id
                                && card.unsigned.signer_device_generation == generation
                                && card.unsigned.inline_manifest_proof.is_some()
                        })
                    })
                    .or_else(|| {
                        cached
                            .cards()
                            .iter()
                            .find(|card| card.unsigned.inline_manifest_proof.is_some())
                    });
                let Some(card) = card else {
                    // A card adopted through an earlier refresh carries no inline proof;
                    // its manifest is trusted already, so it is the baseline as it stands.
                    let baseline = cached.manifest().clone();
                    app.store()
                        .manifests()
                        .get_trusted(peer, baseline.manifest_id)?
                        .filter(|trusted| *trusted == baseline)
                        .ok_or(ManifestRefreshNetworkError::Unavailable)?;
                    return Ok(baseline);
                };
                let proof = hub_core::codec::decode_canonical_body::<ManifestGovernanceProof>(
                    card.unsigned
                        .inline_manifest_proof
                        .as_ref()
                        .ok_or(ManifestRefreshNetworkError::Unavailable)?
                        .as_slice(),
                )?;
                let manifest = proof.manifest.decode()?;
                if manifest != *cached.manifest()
                    || manifest.manifest_id != card.unsigned.manifest_id
                    || manifest.id_body.account_id != peer
                {
                    return Err(ManifestRefreshNetworkError::Unavailable);
                }
                hub_crypto::check_hub_card(card, &manifest)?;
                (manifest, proof.governance_operations.as_slice().to_vec())
            } else {
                (
                    guard
                        .current_manifest()
                        .cloned()
                        .ok_or(ManifestRefreshNetworkError::Unavailable)?,
                    snapshot.operations,
                )
            };
            let mut catalog = hub_viewbase::ManifestCatalog::new();
            catalog.validate_and_insert(&baseline, &baseline_operations)?;
            let validated = catalog
                .validated_manifest(baseline.manifest_id)
                .ok_or(ManifestRefreshNetworkError::Unavailable)?;
            app.store().manifests().put_trusted(&validated)?;
            // A closure evicted since the snapshot leaves nothing holding the peer.
            app.store()
                .release_peer_manifests_if_unheld(baseline.id_body.account_id)
                .map_err(|_| ManifestRefreshNetworkError::Unavailable)?;
            Ok::<_, ManifestRefreshNetworkError>(baseline)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)??;
        // #181: a preferred device the held manifest does not list -- one that just reached
        // this device: a device the contact added, or the one a restore made -- is asked
        // first, as it may be the only one that answers. Its answer is verified from the
        // contact's account root as every refresh is.
        if let Some((device_id, generation, destination)) = preferred.as_ref()
            && active_device(&baseline, *device_id, *generation).is_err()
        {
            match tokio::time::timeout(
                std::time::Duration::from_secs(15),
                self.refresh_accepted_contact_from(
                    endpoint,
                    destination.clone(),
                    local,
                    device,
                    peer,
                    (*device_id, *generation),
                    baseline.clone(),
                    Responder::Unlisted,
                    entropy,
                ),
            )
            .await
            {
                Ok(Ok(report)) => return Ok(report),
                Ok(Err(error)) => tracing::debug!(
                    ?error,
                    "manifest refresh: the contact's unlisted device did not answer"
                ),
                Err(_) => tracing::debug!(
                    "manifest refresh: the contact's unlisted device did not answer in time"
                ),
            }
        }
        let candidates = match crate::delivery_retry::recipient_devices::refresh_candidates(
            &self.app,
            local,
            peer,
            unix_now_ms_saturating(),
        ) {
            Ok(candidates) => candidates,
            Err(error) => {
                // No current device list (a refresh is required, say): only the armed
                // route's device, whose card supplied the baseline, is left to try.
                let Some((device_id, generation, destination)) = preferred else {
                    return Err(ManifestRefreshNetworkError::RecipientCandidates(Box::new(
                        error,
                    )));
                };
                return match tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    self.refresh_accepted_contact_from_manifest(
                        endpoint,
                        destination,
                        local,
                        device,
                        peer,
                        device_id,
                        generation,
                        baseline,
                        entropy,
                    ),
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => Err(ManifestRefreshNetworkError::Unavailable),
                };
            }
        };
        // The armed route's device ranks with the others: it is often the stale card's
        // signer, which may be the one device that is off.
        let candidates = crate::delivery_retry::recipient_devices::prefer_active(
            endpoint,
            candidates,
            |candidate| candidate.destination.id,
        )
        .await;
        let mut last = None;
        for candidate in candidates {
            match tokio::time::timeout(
                std::time::Duration::from_secs(15),
                self.refresh_accepted_contact_from_manifest(
                    endpoint,
                    candidate.destination,
                    local,
                    device,
                    peer,
                    candidate.device_id,
                    candidate.generation,
                    baseline.clone(),
                    entropy,
                ),
            )
            .await
            {
                Ok(Ok(report)) => return Ok(report),
                Ok(Err(error)) => last = Some(error),
                Err(_) => last = Some(ManifestRefreshNetworkError::Unavailable),
            }
        }
        Err(last.unwrap_or(ManifestRefreshNetworkError::Unavailable))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn refresh_accepted_contact_from_manifest<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_account: AccountId,
        local_device: &DeviceKeyBundle,
        peer_account: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        peer_manifest: DeviceManifest,
        entropy: &mut E,
    ) -> Result<AcceptedContactManifestRefreshReport, ManifestRefreshNetworkError> {
        self.refresh_accepted_contact_from(
            endpoint,
            destination,
            local_account,
            local_device,
            peer_account,
            (responder_device_id, responder_device_generation),
            peer_manifest,
            Responder::Listed,
            entropy,
        )
        .await
    }

    /// The refresh itself. A [`Responder::Listed`] responder must be active in `peer_manifest`,
    /// the trusted baseline, at `destination`; an unlisted one is only dialed there, and its
    /// answer counts when the target authority it proves lists it at that endpoint
    /// (`adopt_accepted_contact_manifest_refresh`).
    #[allow(clippy::too_many_arguments)]
    async fn refresh_accepted_contact_from<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_account: AccountId,
        local_device: &DeviceKeyBundle,
        peer_account: AccountId,
        (responder_device_id, responder_device_generation): (DeviceId, u32),
        peer_manifest: DeviceManifest,
        responder: Responder,
        entropy: &mut E,
    ) -> Result<AcceptedContactManifestRefreshReport, ManifestRefreshNetworkError> {
        if local_account == peer_account {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }
        let local_endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        let destination_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        let requester_device_id = local_device.device_id();
        let requester_device_generation = local_device.generation();
        let requester_signing_key = local_device.signing_key().public_key();
        let requester_encryption_key = local_device.encryption_key().public_key();
        let app = Arc::clone(&self.app);
        let permit = acquire_manifest_refresh_blocking_permit().await?;
        let manifest = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            require_accepted_contact(&app, local_account, peer_account)?;
            let loaded = load_governance(app.store(), local_account)?;
            let complete = validate_complete_governance(local_account, &loaded.operations)?;
            if complete.reduction().governance_heads != loaded.frontier {
                return Err(ManifestRefreshNetworkError::Unavailable);
            }
            let authority = complete.authority_snapshot()?;
            let manifest = authority.manifest().clone();
            let requester =
                active_device(&manifest, requester_device_id, requester_device_generation)?;
            let trusted_peer_manifest = app
                .store()
                .manifests()
                .get_trusted(peer_account, peer_manifest.manifest_id)?
                .ok_or(ManifestRefreshNetworkError::Unavailable)?;
            if trusted_peer_manifest != peer_manifest {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
            if responder == Responder::Listed
                && active_device(
                    &peer_manifest,
                    responder_device_id,
                    responder_device_generation,
                )?
                .iroh_endpoint_id
                    != destination_id
            {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
            if requester.signing_public_key != requester_signing_key
                || requester.encryption_public_key != requester_encryption_key
                || requester.iroh_endpoint_id != local_endpoint_id
            {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
            Ok(manifest)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)??;
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let request =
            local_device.sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                requester_account: local_account,
                requester_device_id: local_device.device_id(),
                requester_device_generation: local_device.generation(),
                requester_manifest_id: manifest.manifest_id,
                initiator_endpoint_id: local_endpoint_id,
                responder_account: peer_account,
                responder_device_id,
                responder_device_generation,
                responder_endpoint_id: destination_id,
                request_nonce: ManifestRefreshRequestNonce::from_bytes(nonce),
                limit: RESPONSE_PAGE_RECORDS,
            })?;
        let response = self.client.fetch(endpoint, destination, &request).await?;
        let (authenticated_peer, pages) = response.into_parts();
        let connection = ManifestRefreshConnection::new(local_endpoint_id, authenticated_peer);
        let app = Arc::clone(&self.app);
        let permit = acquire_manifest_refresh_blocking_permit().await?;
        let now_ms = unix_now_ms_saturating();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let card_manifest = || {
                app.store()
                    .hub_cards()
                    .current(peer_account)
                    .ok()
                    .flatten()
                    .map(|card| card.manifest_id())
            };
            let before = card_manifest();
            app.adopt_accepted_contact_manifest_refresh(connection, &request, &pages, now_ms)
                .inspect(|_report| {
                    // Test round #13: the contact's device list changed, so our profile card
                    // is due to it again and reaches the new device (`ProfilePublication`).
                    if card_manifest() != before
                        && let Err(error) = app
                            .store()
                            .forget_profile_card_publications(&[peer_account])
                    {
                        tracing::debug!(?error, "manifest refresh: profile resend not armed");
                    }
                    app.notify_peer_account_state_changed(local_account, peer_account);
                })
                .map_err(ManifestRefreshNetworkError::from)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)?
    }
}

/// Whether a contact refresh's responder is listed in the trusted baseline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Responder {
    Listed,
    Unlisted,
}

fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), ManifestRefreshNetworkError> {
    let view = app.current_view(local_account)?;
    let accepted = view
        .contact(peer_account)
        .is_some_and(|contact| contact.state == ContactState::ACCEPTED);
    if accepted {
        Ok(())
    } else {
        Err(ManifestRefreshNetworkError::Unauthorized)
    }
}

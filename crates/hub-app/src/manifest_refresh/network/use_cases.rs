use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, IrohEndpointId},
    manifest::{DeviceManifest, ManifestGovernanceProof, ManifestProofBytes},
    manifest_refresh::ManifestRefreshRequestUnsigned,
    wire::{ContactState, ManifestRefreshRequestNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_net::{IrohEndpoint, IrohEndpointAddr, ManifestRefreshClient};
use hub_store::OutboxDelivery;
use hub_viewbase::validate_complete_governance;

use super::{
    ManifestRefreshNetworkError, RESPONSE_PAGE_RECORDS, acquire_manifest_refresh_blocking_permit,
    active_device,
};
use crate::{
    AcceptedContactManifestRefreshReport, HubApp, ManifestRefreshConnection,
    SameAccountManifestRefreshReport, rebuild::load_governance,
};

#[derive(Clone, Debug)]
pub struct AcceptedContactDeliveryRefreshReport {
    pub manifest: AcceptedContactManifestRefreshReport,
    pub delivery: Option<OutboxDelivery>,
}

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
        let app = Arc::clone(&self.app);
        let permit = acquire_manifest_refresh_blocking_permit().await?;
        let now_ms = system_now_ms();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            app.adopt_same_account_manifest_refresh(connection, &request, &pages, now_ms)
                .map_err(ManifestRefreshNetworkError::from)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)?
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
            None,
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
                    })
                    .ok_or(ManifestRefreshNetworkError::Unavailable)?;
                let proof = hub_core::codec::decode_canonical_body::<ManifestGovernanceProof>(
                    card.unsigned
                        .inline_manifest_proof
                        .as_ref()
                        .ok_or(ManifestRefreshNetworkError::Unavailable)?
                        .as_slice(),
                )?;
                if proof.manifest != *cached.manifest()
                    || proof.manifest.manifest_id != card.unsigned.manifest_id
                    || proof.manifest.id_body.account_id != peer
                {
                    return Err(ManifestRefreshNetworkError::Unavailable);
                }
                hub_crypto::verify_hub_card(card, &proof.manifest)?;
                (
                    proof.manifest,
                    proof.governance_operations.as_slice().to_vec(),
                )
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
            Ok::<_, ManifestRefreshNetworkError>(baseline)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)??;
        let candidates = match crate::delivery_retry::recipient_devices::refresh_candidates(
            &self.app,
            local,
            peer,
            system_now_ms(),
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
                        None,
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
                    None,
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
    pub(crate) async fn refresh_accepted_contact_for_publication<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_account: AccountId,
        local_device: &DeviceKeyBundle,
        peer_account: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        expected_local_route_digest: hub_core::ids::DeviceRouteEnvelopeDigest,
        entropy: &mut E,
    ) -> Result<AcceptedContactManifestRefreshReport, ManifestRefreshNetworkError> {
        let baseline = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(ManifestRefreshNetworkError::Unavailable)?
            .manifest()
            .clone();
        self.refresh_accepted_contact_from_manifest(
            endpoint,
            destination,
            local_account,
            local_device,
            peer_account,
            responder_device_id,
            responder_device_generation,
            baseline,
            Some(expected_local_route_digest),
            entropy,
        )
        .await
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
        expected_local_route_digest: Option<hub_core::ids::DeviceRouteEnvelopeDigest>,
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
        let publication_observed_now_ms = system_now_ms();
        let (manifest, publication_guard) = tokio::task::spawn_blocking(move || {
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
            let responder = active_device(
                &peer_manifest,
                responder_device_id,
                responder_device_generation,
            )?;
            if requester.signing_public_key != requester_signing_key
                || requester.encryption_public_key != requester_encryption_key
                || requester.iroh_endpoint_id != local_endpoint_id
                || responder.iroh_endpoint_id != destination_id
            {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
            let publication_guard = expected_local_route_digest
                .map(|expected| {
                    let (route, token) = app.store().device_routes().selected_with_token(
                        &authority,
                        hub_store::DeviceRouteSelector {
                            account_id: local_account,
                            device_id: requester_device_id,
                            device_generation: requester_device_generation,
                        },
                        local_endpoint_id,
                        publication_observed_now_ms,
                    )?;
                    if hub_core::manifest::derive_device_route_envelope_digest(&route)? != expected
                    {
                        return Err(ManifestRefreshNetworkError::ConcurrentMutation);
                    }
                    Ok(
                        crate::manifest_refresh::AcceptedContactPublicationGuard::new(
                            authority.clone(),
                            token,
                            local_endpoint_id,
                        ),
                    )
                })
                .transpose()?;
            Ok((manifest, publication_guard))
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)??;
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let request =
            local_device.sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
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
        let now_ms = system_now_ms();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match publication_guard {
                Some(guard) => app.adopt_accepted_contact_manifest_refresh_for_publication(
                    connection, &request, &pages, now_ms, guard,
                ),
                None => app
                    .adopt_accepted_contact_manifest_refresh(connection, &request, &pages, now_ms),
            }
            .map_err(ManifestRefreshNetworkError::from)
        })
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn refresh_accepted_contact_delivery<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_account: AccountId,
        local_device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
        peer_account: AccountId,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        delivery_id: DeliveryId,
        entropy: &mut E,
    ) -> Result<AcceptedContactDeliveryRefreshReport, ManifestRefreshNetworkError> {
        let manifest = self
            .refresh_accepted_contact(
                endpoint,
                destination,
                local_account,
                local_device.as_ref(),
                peer_account,
                responder_device_id,
                responder_device_generation,
                entropy,
            )
            .await?;
        let delivery = self
            .app
            .friend_packet_authoring()
            .refresh_stale_recipient_manifest(
                local_device,
                local_manifest_proof,
                delivery_id,
                entropy,
            )
            .await
            .map_err(|error| ManifestRefreshNetworkError::FriendPacket(Box::new(error)))?;
        Ok(AcceptedContactDeliveryRefreshReport { manifest, delivery })
    }
}

fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), ManifestRefreshNetworkError> {
    let checkpoint = match app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)?
    {
        Some(checkpoint) => checkpoint,
        None => app.rebuild_account_view(local_account)?,
    };
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[index].state == ContactState::ACCEPTED
        });
    if accepted {
        Ok(())
    } else {
        Err(ManifestRefreshNetworkError::Unauthorized)
    }
}

fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

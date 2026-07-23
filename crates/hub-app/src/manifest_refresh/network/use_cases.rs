use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, IrohEndpointId},
    manifest::{DeviceManifest, ManifestProofBytes},
    manifest_refresh::ManifestRefreshRequestUnsigned,
    wire::{ContactState, ManifestRefreshRequestNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_net::{IrohEndpoint, IrohEndpointAddr, ManifestRefreshClient};
use hub_store::{OutboxDelivery, TransportBindingSelector};
use hub_viewbase::validate_complete_governance;

use super::{
    ManifestRefreshNetworkError, RESPONSE_PAGE_RECORDS, acquire_manifest_refresh_blocking_permit,
    active_device, recheck_binding_token, selected_binding_with_token,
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
        let (manifest, requester_binding, requester_token, responder_binding, responder_token) =
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let loaded = load_governance(app.store(), account_id)?;
                let complete = validate_complete_governance(account_id, &loaded.operations)?;
                if complete.reduction().governance_heads != loaded.frontier {
                    return Err(ManifestRefreshNetworkError::Unavailable);
                }
                let manifest = complete.authority_snapshot()?.manifest().clone();
                let requester =
                    active_device(&manifest, requester_device_id, requester_device_generation)?;
                active_device(&manifest, responder_device_id, responder_device_generation)?;
                if requester.signing_public_key != requester_signing_key
                    || requester.encryption_public_key != requester_encryption_key
                {
                    return Err(ManifestRefreshNetworkError::Unauthorized);
                }
                let requester_selector = TransportBindingSelector {
                    account_id,
                    device_id: requester_device_id,
                    device_generation: requester_device_generation,
                };
                let responder_selector = TransportBindingSelector {
                    account_id,
                    device_id: responder_device_id,
                    device_generation: responder_device_generation,
                };
                let requester_binding =
                    selected_binding_with_token(&app, requester_selector, local_endpoint_id)?;
                let responder_binding =
                    selected_binding_with_token(&app, responder_selector, destination_id)?;
                Ok((
                    manifest,
                    requester_binding.0,
                    requester_binding.1,
                    responder_binding.0,
                    responder_binding.1,
                ))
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
                initiator_endpoint_id: requester_binding.unsigned.iroh_endpoint_id,
                responder_account: account_id,
                responder_device_id,
                responder_device_generation,
                responder_endpoint_id: responder_binding.unsigned.iroh_endpoint_id,
                request_nonce: ManifestRefreshRequestNonce::from_bytes(nonce),
                limit: RESPONSE_PAGE_RECORDS,
            })?;
        recheck_binding_token(&self.app, &requester_token)?;
        recheck_binding_token(&self.app, &responder_token)?;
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
            let manifest = complete.authority_snapshot()?.manifest().clone();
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
                || requester.transport_binding.unsigned.iroh_endpoint_id != local_endpoint_id
                || responder.transport_binding.unsigned.iroh_endpoint_id != destination_id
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
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            app.adopt_accepted_contact_manifest_refresh(connection, &request, &pages)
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
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)?
        .ok_or(ManifestRefreshNetworkError::Unauthorized)?;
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

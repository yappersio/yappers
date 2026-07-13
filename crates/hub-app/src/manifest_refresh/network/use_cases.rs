use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId},
    manifest_refresh::ManifestRefreshRequestUnsigned,
    wire::{ManifestRefreshRequestNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_net::{IrohEndpoint, IrohEndpointAddr, ManifestRefreshClient};
use hub_viewbase::validate_complete_governance;

use super::{
    ManifestRefreshNetworkError, RESPONSE_PAGE_RECORDS, acquire_manifest_refresh_blocking_permit,
    active_device,
};
use crate::{
    HubApp, SameAccountManifestRefreshConnection, SameAccountManifestRefreshReport,
    rebuild::load_governance,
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
        let connection =
            SameAccountManifestRefreshConnection::new(local_endpoint_id, authenticated_peer);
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
}

fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

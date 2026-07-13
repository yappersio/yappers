//! Restore an accepted contact route from durable signed relationship evidence.

use std::{collections::BTreeMap, sync::Arc};

use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId},
    manifest::DeviceManifest,
    wire::ContactState,
};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use hub_viewbase::RelationshipLaneSelector;

use crate::{AcceptedContactManifestRefreshReport, HubApp, ManifestRefreshNetworkError};

#[derive(Clone, Debug)]
pub struct ContactRetrieveReport {
    pub peer_account: AccountId,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub manifest: AcceptedContactManifestRefreshReport,
}

pub struct ContactRetrieveUseCases {
    app: Arc<HubApp>,
}

impl ContactRetrieveUseCases {
    pub(crate) fn new(app: Arc<HubApp>) -> Self {
        Self { app }
    }

    pub async fn retrieve<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_account: AccountId,
        local_device: &DeviceKeyBundle,
        peer_account: AccountId,
        entropy: &mut E,
    ) -> Result<ContactRetrieveReport, ContactRetrieveError> {
        let destination_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        let candidate = select_candidate(&self.app, local_account, peer_account, destination_id)?;
        let manifest = self
            .app
            .manifest_refresh()
            .refresh_accepted_contact_from_manifest(
                endpoint,
                destination,
                local_account,
                local_device,
                peer_account,
                candidate.device_id,
                candidate.device_generation,
                candidate.manifest,
                entropy,
            )
            .await?;
        Ok(ContactRetrieveReport {
            peer_account,
            responder_device_id: candidate.device_id,
            responder_device_generation: candidate.device_generation,
            manifest,
        })
    }
}

struct RetrieveCandidate {
    device_id: DeviceId,
    device_generation: u32,
    manifest: DeviceManifest,
}

fn select_candidate(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    destination_id: IrohEndpointId,
) -> Result<RetrieveCandidate, ContactRetrieveError> {
    if local_account == peer_account {
        return Err(ContactRetrieveError::NotCrossAccount);
    }
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)?
        .ok_or(ContactRetrieveError::AccountViewUnavailable)?;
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
    if !accepted {
        return Err(ContactRetrieveError::ContactNotAccepted);
    }

    let mut candidates = BTreeMap::new();
    for head in checkpoint
        .snapshot
        .id_body
        .relationship_heads
        .as_slice()
        .iter()
        .filter(|head| head.event_account == peer_account && head.peer_account == local_account)
    {
        let selector = RelationshipLaneSelector {
            event_account: head.event_account,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
        };
        let Some(lane) = app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
        else {
            continue;
        };
        let Some(event) = lane
            .events
            .iter()
            .find(|event| event.unsigned.event_id == head.event_id)
        else {
            continue;
        };
        let body = &event.unsigned.id_body;
        if body.account_id != peer_account
            || body.peer_account != local_account
            || body.author_device_id != head.device_id
            || body.author_device_generation != head.device_generation
        {
            continue;
        }
        let Some(manifest) = app
            .store()
            .manifests()
            .get_trusted(peer_account, body.author_manifest_id)?
        else {
            continue;
        };
        let matches_endpoint = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| {
                device.device_id == head.device_id
                    && device.device_generation == head.device_generation
                    && device.transport_binding.unsigned.iroh_endpoint_id == destination_id
            });
        if matches_endpoint {
            candidates.insert(
                (head.device_id, head.device_generation),
                RetrieveCandidate {
                    device_id: head.device_id,
                    device_generation: head.device_generation,
                    manifest,
                },
            );
        }
    }
    let mut candidates = candidates.into_values();
    let candidate = candidates
        .next()
        .ok_or(ContactRetrieveError::ResponderNotProven)?;
    if candidates.next().is_some() {
        return Err(ContactRetrieveError::AmbiguousResponder);
    }
    Ok(candidate)
}

#[derive(Debug, thiserror::Error)]
pub enum ContactRetrieveError {
    #[error("contact retrieve requires two different accounts")]
    NotCrossAccount,
    #[error("current account view is unavailable")]
    AccountViewUnavailable,
    #[error("contact is not accepted")]
    ContactNotAccepted,
    #[error("connected responder is not proven by retained relationship evidence")]
    ResponderNotProven,
    #[error("multiple retained devices claim the connected responder EndpointId")]
    AmbiguousResponder,
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    Relationship(#[from] hub_store::RelationshipStoreError),
    #[error(transparent)]
    Manifest(#[from] hub_store::ManifestStoreError),
    #[error("contact manifest refresh failed: {0}")]
    Refresh(Box<ManifestRefreshNetworkError>),
}

impl From<ManifestRefreshNetworkError> for ContactRetrieveError {
    fn from(error: ManifestRefreshNetworkError) -> Self {
        Self::Refresh(Box::new(error))
    }
}

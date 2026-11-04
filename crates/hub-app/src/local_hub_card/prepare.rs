//! Local live cards follow current account governance and atomically retain their
//! signed route. Mailbox placement and permanent lookup keys are separate owners.
use super::{LocalHubCardError, PreparedLocalHubCard};
use crate::{HubApp, LocalDeviceNode, LocalDeviceRouteEnvelopeError, rebuild::load_governance};
use hub_core::{
    hub_card::HubCard,
    ids::AccountId,
    manifest::{DeviceManifest, DeviceRouteEnvelope},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::{HubCardStoreError, LocalIdentity};
use hub_viewbase::validate_complete_governance;

impl HubApp {
    /// Reads the current live card, independently of discovery-code publication.
    pub fn prepared_local_hub_card(
        &self,
        now_ms: u64,
    ) -> Result<Option<PreparedLocalHubCard>, LocalHubCardError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        Ok(current_local_card(self, identity.account_id(), now_ms)?.map(prepared))
    }

    /// Prepares a route selected past the current corrected millisecond.
    pub(crate) fn prepare_local_hub_card_for_active_device(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<PreparedLocalHubCard, LocalHubCardError> {
        let minimum = now_ms
            .checked_add(1)
            .ok_or(LocalDeviceRouteEnvelopeError::ExpiryOverflow)?;
        self.prepare_local_hub_card_for_active_device_through(
            identity, endpoint, device, now_ms, minimum,
        )
    }

    /// Signs and atomically installs one current card/route under the route-owner guard.
    pub(crate) fn prepare_local_hub_card_for_active_device_through(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        now_ms: u64,
        minimum_selection_expires_at_ms: u64,
    ) -> Result<PreparedLocalHubCard, LocalHubCardError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(LocalHubCardError::LocalIdentityMismatch);
        }
        #[cfg(test)]
        crate::local_device::run_before_local_device_route_operation_hook(identity.account_id());
        let _operation = self
            .local_device_route_operations
            .lock()
            .map_err(|_| LocalDeviceRouteEnvelopeError::OperationUnavailable)?;
        let route = self.prepare_local_device_route_through(
            identity,
            endpoint,
            device,
            now_ms,
            minimum_selection_expires_at_ms,
        )?;
        let account = identity.account_id();
        let current = self
            .store()
            .hub_cards()
            .local_route_for_authority_refresh(account)?;
        let loaded = load_governance(self.store(), account)?;
        let governance = validate_complete_governance(account, &loaded.operations)?;
        if governance.reduction().governance_heads != loaded.frontier {
            return Err(LocalHubCardError::GovernanceFrontierMismatch);
        }
        let manifest = governance.authority_snapshot()?.manifest().clone();
        let repo = self.store().mailbox();
        let mailbox_error = |error| {
            LocalHubCardError::Publication(Box::new(
                crate::mailbox::authority::current::AuthorityPublishError::from(error),
            ))
        };
        if repo
            .load_control_authority(account, account)
            .map_err(mailbox_error)?
            .is_none()
        {
            let authority = hub_viewbase::ValidatedMailboxAuthority::validate(
                account,
                loaded.operations.clone(),
            )
            .map_err(|_| LocalHubCardError::GovernanceFrontierMismatch)?;
            let prepared = repo
                .prepare_control_authority(account, authority)
                .map_err(mailbox_error)?;
            repo.install_control_authority(prepared)
                .map_err(mailbox_error)?;
        }
        if let Some(card) = current
            .as_ref()
            .filter(|card| matches_current(card, identity, device, &route, &manifest))
        {
            return Ok(prepared(card.clone()));
        }
        let card = super::card::build(
            identity,
            device,
            current.as_ref(),
            route,
            &manifest,
            &loaded.operations,
        )?;
        self.install_local_hub_card(&card, now_ms)?;
        Ok(prepared(card))
    }

    /// Refreshes the signed card and route together, or the route alone before a card exists.
    pub(crate) fn refresh_local_hub_card_route_through_for_active_device(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        now_ms: u64,
        minimum_selection_expires_at_ms: u64,
    ) -> Result<DeviceRouteEnvelope, LocalHubCardError> {
        if self
            .store()
            .hub_cards()
            .local_route_for_authority_refresh(identity.account_id())?
            .is_none()
        {
            return self
                .refresh_local_device_route_through(
                    identity,
                    endpoint,
                    device,
                    now_ms,
                    minimum_selection_expires_at_ms,
                )
                .map_err(Into::into);
        }
        self.prepare_local_hub_card_for_active_device_through(
            identity,
            endpoint,
            device,
            now_ms,
            minimum_selection_expires_at_ms,
        )?
        .card()
        .unsigned
        .route
        .clone()
        .ok_or(LocalHubCardError::LocalRouteUnavailable)
    }
}

impl LocalDeviceNode {
    /// Prepares and atomically installs this device's current signed live route.
    pub fn prepare_local_hub_card(
        &self,
        app: &HubApp,
        now_ms: u64,
    ) -> Result<PreparedLocalHubCard, LocalHubCardError> {
        app.prepare_local_hub_card_for_active_device(
            self.identity(),
            self.endpoint(),
            self.signing_device(),
            now_ms,
        )
    }
}

pub(super) fn current_local_card(
    app: &HubApp,
    account: AccountId,
    now_ms: u64,
) -> Result<Option<HubCard>, HubCardStoreError> {
    Ok(app
        .store()
        .hub_cards()
        .local_route_card(account)?
        .filter(|card| {
            card.unsigned
                .route
                .as_ref()
                .is_none_or(|route| route.unsigned.expires_at_ms > now_ms)
        }))
}
fn prepared(card: HubCard) -> PreparedLocalHubCard {
    PreparedLocalHubCard { card }
}
fn matches_current(
    card: &HubCard,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    route: &DeviceRouteEnvelope,
    manifest: &DeviceManifest,
) -> bool {
    card.unsigned.account_id == identity.account_id()
        && card.unsigned.signer_device_id == identity.device_id()
        && card.unsigned.signer_device_generation == identity.device_generation()
        && card.unsigned.signer_public_key == device.signing_key().public_key()
        && card.unsigned.iroh_endpoint_id == identity.iroh_endpoint_id()
        && card.unsigned.route.as_ref() == Some(route)
        && card.unsigned.manifest_id == manifest.manifest_id
        && card.unsigned.manifest_generation == manifest.id_body.generation
}

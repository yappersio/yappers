use super::*;

impl DeliveryMailboxTarget {
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        sender: Arc<DeviceKeyBundle>,
    ) -> Result<Self, DeliveryRetryError> {
        if local_account == peer_account {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let authority = app.current_manifest_authority(local_account)?;
        let manifest = authority.manifest();
        let entry = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == sender.device_id()
                    && entry.device_generation == sender.generation()
            })
            .ok_or(DeliveryRetryError::InvalidMailboxTarget)?;
        if entry.signing_public_key != sender.signing_key().public_key()
            || entry.encryption_public_key != sender.encryption_key().public_key()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let current = app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let peer_manifest = recipient_devices::current_manifest(app, local_account, peer_account)?;
        let mut matching = current.cards().iter().filter(|card| {
            card.unsigned.mailbox_service_endpoint_id.as_bytes() == destination.id.as_bytes()
                && mailbox_card_is_current_capability(current.manifest(), &peer_manifest, card)
        });
        let card = matching
            .next()
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        if matching.any(|other| {
            other.unsigned.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
                || other.unsigned.friend_submission_secret != card.unsigned.friend_submission_secret
        }) {
            return Err(DeliveryRetryError::MailboxRouteStale);
        }
        Ok(Self {
            destination,
            local_account,
            peer_account,
            inbox_id: card.unsigned.mailbox_inbox_id,
            submission_secret: card.unsigned.friend_submission_secret.clone(),
            sender,
            sender_manifest_id: manifest.manifest_id,
            sender_mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            sender_endpoint_id: entry.iroh_endpoint_id,
        })
    }

    pub(super) fn validate_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        self.validate_sender_current(app)?;
        let current = app
            .store()
            .hub_cards()
            .current(self.peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let peer_manifest =
            recipient_devices::current_manifest(app, self.local_account, self.peer_account)?;
        if !current.cards().iter().any(|card| {
            mailbox_card_is_current_capability(current.manifest(), &peer_manifest, card)
                && card.unsigned.mailbox_service_endpoint_id.as_bytes()
                    == self.destination.id.as_bytes()
                && card.unsigned.mailbox_inbox_id == self.inbox_id
                && card.unsigned.friend_submission_secret == self.submission_secret
        }) {
            return Err(DeliveryRetryError::MailboxRouteStale);
        }
        Ok(())
    }

    pub(super) fn for_current_peer(&self, app: &HubApp) -> Result<Self, DeliveryRetryError> {
        let current = app
            .store()
            .hub_cards()
            .current(self.peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let peer_manifest =
            recipient_devices::current_manifest(app, self.local_account, self.peer_account)?;
        let card = current
            .cards()
            .iter()
            .find(|card| {
                mailbox_card_is_current_capability(current.manifest(), &peer_manifest, card)
            })
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let destination = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        )
        .or_else(|_| {
            IrohEndpointId::from_bytes(card.unsigned.mailbox_service_endpoint_id.as_bytes())
                .map(IrohEndpointAddr::new)
                .map_err(|_| hub_net::EndpointHintError::InvalidEndpointId)
        })?;
        Self::new(
            app,
            self.local_account,
            self.peer_account,
            destination,
            Arc::clone(&self.sender),
        )
    }

    pub(super) fn validate_sender_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        let authority = app.current_manifest_authority(self.local_account)?;
        let manifest = authority.manifest();
        let sender_is_current = manifest.manifest_id == self.sender_manifest_id
            && manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.sender.device_id()
                        && entry.device_generation == self.sender.generation()
                        && entry.signing_public_key == self.sender.signing_key().public_key()
                        && entry.encryption_public_key == self.sender.encryption_key().public_key()
                        && entry.iroh_endpoint_id == self.sender_endpoint_id
                });
        if !sender_is_current {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(())
    }
}

impl DeliveryMailboxDeleteTarget {
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        sender: Arc<DeviceKeyBundle>,
    ) -> Result<Self, DeliveryRetryError> {
        if local_account == peer_account {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let authority = app.current_manifest_authority(local_account)?;
        let manifest = authority.manifest();
        let entry = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == sender.device_id()
                    && entry.device_generation == sender.generation()
            })
            .ok_or(DeliveryRetryError::InvalidMailboxTarget)?;
        if entry.signing_public_key != sender.signing_key().public_key()
            || entry.encryption_public_key != sender.encryption_key().public_key()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(Self {
            destination,
            local_account,
            peer_account,
            sender,
            sender_manifest_id: manifest.manifest_id,
            sender_mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            sender_endpoint_id: entry.iroh_endpoint_id,
        })
    }

    pub(super) fn validate_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        let authority = app.current_manifest_authority(self.local_account)?;
        let manifest = authority.manifest();
        let sender_is_current = manifest.manifest_id == self.sender_manifest_id
            && manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.sender.device_id()
                        && entry.device_generation == self.sender.generation()
                        && entry.signing_public_key == self.sender.signing_key().public_key()
                        && entry.encryption_public_key == self.sender.encryption_key().public_key()
                        && entry.iroh_endpoint_id == self.sender_endpoint_id
                });
        if sender_is_current {
            Ok(())
        } else {
            Err(DeliveryRetryError::InvalidMailboxTarget)
        }
    }
}

impl DeliveryMailboxTarget {
    pub(crate) fn delete_target(&self) -> DeliveryMailboxDeleteTarget {
        DeliveryMailboxDeleteTarget {
            destination: self.destination.clone(),
            local_account: self.local_account,
            peer_account: self.peer_account,
            sender: Arc::clone(&self.sender),
            sender_manifest_id: self.sender_manifest_id,
            sender_mailbox_inbox_id: self.sender_mailbox_inbox_id,
            sender_endpoint_id: self.sender_endpoint_id,
        }
    }
}

/// Whether a mailbox answered a submit by storing the copy. `RETRY_LATER`
/// (its rate limits, or a full queue) stores nothing, so the delivery stays
/// pending without a recorded copy and its next retry, at the regular
/// backoff, submits again.
pub(super) fn mailbox_submit_stored(outcome: MailboxOutcome) -> bool {
    outcome == MailboxOutcome::ACCEPTED
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MailboxMaintenance {
    NotDue,
    Acknowledged(hub_store::OutboxMailboxCopyState),
    Failed,
}

pub(super) enum DeliveryRefreshOutcome {
    Ready(Box<hub_store::OutboxDelivery>),
    Changed,
    MissingSourceDeferred,
}

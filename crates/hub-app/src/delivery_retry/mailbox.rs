//! Current exact contact intents share the existing live hedge and relationship fence.
//! No card mailbox fields, single-copy ledger or delete RPC exists here; an expired
//! pending copy renews through a new outbox revision in its own carrier.
use super::*;
use crate::mailbox::{
    fetch::FetchOpportunity,
    resources::{AccountResources, store_turn_deadline},
    send::{
        SendOpportunity, SendWork,
        attempt::{ContactAttemptRuntime, ContactObservation},
        materialize::{MaterializeError, packet},
        next_work,
    },
};
use hub_core::mailbox::copy::Wake;
use hub_store::mailbox::MailboxError;
use tokio::time::{Instant, timeout_at};

impl DeliveryMailboxTarget {
    /// Captures only the current local author. Remote capabilities are loaded
    /// from their verified repository at each attempt, independently of live cards.
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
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
                    && entry.signing_public_key == sender.signing_key().public_key()
                    && entry.encryption_public_key == sender.encryption_key().public_key()
            })
            .ok_or(DeliveryRetryError::InvalidMailboxTarget)?;
        Ok(Self {
            local_account,
            peer_account,
            sender,
            sender_manifest_id: manifest.manifest_id,
            sender_endpoint_id: entry.iroh_endpoint_id,
        })
    }
    pub(super) fn validate_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        self.validate_sender_current(app)
    }
    pub(super) fn for_current_peer(&self, app: &HubApp) -> Result<Self, DeliveryRetryError> {
        Self::new(
            app,
            self.local_account,
            self.peer_account,
            Arc::clone(&self.sender),
        )
    }
    pub(super) fn validate_sender_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        let current = Self::new(
            app,
            self.local_account,
            self.peer_account,
            Arc::clone(&self.sender),
        )?;
        if !self.same_route_as(&current) {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MailboxMaintenance {
    NotDue,
    Acknowledged,
    Failed,
    Refused,
}
pub(super) enum DeliveryRefreshOutcome {
    Ready(Box<hub_store::OutboxDelivery>),
    Changed,
    MissingSourceDeferred,
}
impl DeliveryRetry<'_> {
    /// Resumes exact optional protection after a live receipt released the direct outbox.
    pub(crate) async fn retry_delivered_packet_copy(
        &self,
        endpoint: &IrohEndpoint,
        sender: Arc<DeviceKeyBundle>,
        packet: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
    ) -> Result<(), DeliveryRetryError> {
        self.validate_final_friend_packet_content(packet)?;
        let target =
            DeliveryMailboxTarget::new(self.app, packet.from_account, packet.to_account, sender)?;
        self.run_packet_network_attempt(
            packet,
            self.maintain_mailbox_copy(endpoint, &target, packet, now_ms),
        )
        .await??;
        Ok(())
    }

    /// A sender change before first materialization uses the existing revision
    /// authoring transaction. Already frozen Inner bytes remain immutable.
    pub(super) fn unfrozen_sender_authority_changed(
        &self,
        envelope: &hub_core::packet::PacketEnvelope,
    ) -> Result<bool, DeliveryRetryError> {
        if !matches!(
            envelope.kind,
            PacketKind::GENERIC | PacketKind::FRIEND_DECISION
        ) {
            return Ok(false);
        }
        let repo = self.app.store().mailbox();
        let key = hub_store::mailbox::send_intent::SendKey {
            account: envelope.from_account,
            logical_id: envelope.delivery_id,
            revision: envelope.delivery_revision,
            kind: hub_core::mailbox::copy::InnerKind::PACKET,
        };
        let intent = repo
            .load_send(key)
            .map_err(|error| DeliveryRetryError::MailboxRepository(Box::new(error)))?;
        if intent.is_none_or(|intent| intent.row.inner_hash.is_some()) {
            return Ok(false);
        }
        let current = repo
            .control_authority_snapshot(
                envelope.from_account,
                envelope.from_account,
                envelope.from_device,
                envelope.from_device_generation,
            )
            .map_err(|error| DeliveryRetryError::MailboxRepository(Box::new(error)))?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        if !current.active() {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(current
            .manifest_id()
            .ok_or(DeliveryRetryError::MailboxRouteStale)?
            != envelope.sender_manifest_id)
    }

    /// [`Self::maintain_mailbox_copy_once`], with a DM copy's outcome logged at INFO under its
    /// short delivery id (test 0.0.1 #52), so a log shows whether an offline friend's messages
    /// reached the mailbox.
    pub(super) async fn maintain_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
    ) -> Result<MailboxMaintenance, DeliveryRetryError> {
        // A call's offer whose call was answered or ended wakes nobody any more.
        if envelope.content_type.as_str() == hub_core::audio::AUDIO_OFFER_CONTENT_TYPE
            && self.app.dm_calls.is_offer_withdrawn(envelope.delivery_id)
        {
            return Ok(MailboxMaintenance::NotDue);
        }
        let direct_message = crate::message_history::is_direct_message_packet(envelope);
        let delivery = crate::latency_trace::Short(envelope.delivery_id.as_bytes());
        if direct_message {
            tracing::info!(%delivery, revision = envelope.delivery_revision,
                "dm mailbox copy: submitted");
        }
        let result = self
            .maintain_mailbox_copy_once(endpoint, target, envelope, now_ms)
            .await;
        if direct_message {
            match &result {
                Ok(MailboxMaintenance::Acknowledged) => {
                    tracing::info!(%delivery, "dm mailbox copy: acknowledged");
                }
                Ok(MailboxMaintenance::NotDue) => {
                    tracing::info!(%delivery, "dm mailbox copy: already held");
                }
                Ok(MailboxMaintenance::Failed) => {
                    tracing::info!(%delivery, "dm mailbox copy: failed, retried later");
                }
                Ok(MailboxMaintenance::Refused) => {
                    tracing::info!(%delivery, "dm mailbox copy: refused by the mailbox");
                }
                Err(error) => {
                    tracing::info!(%delivery, %error, "dm mailbox copy: failed, still pending");
                }
            }
        }
        result
    }

    async fn maintain_mailbox_copy_once(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
    ) -> Result<MailboxMaintenance, DeliveryRetryError> {
        target.validate_current(self.app)?;
        self.validate_mailbox_packet_current(target, envelope)?;
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes()
            || envelope.from_account != target.local_account
            || envelope.to_account != target.peer_account
            || envelope.from_device != target.sender.device_id()
            || envelope.from_device_generation != target.sender.generation()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        if !matches!(
            envelope.kind,
            PacketKind::GENERIC | PacketKind::FRIEND_DECISION
        ) {
            return Err(DeliveryRetryError::MailboxRequestPending);
        }
        let key = hub_store::mailbox::send_intent::SendKey {
            account: envelope.from_account,
            logical_id: envelope.delivery_id,
            revision: envelope.delivery_revision,
            kind: hub_core::mailbox::copy::InnerKind::PACKET,
        };
        if self
            .app
            .store()
            .mailbox()
            .send_observation(key)
            .map_err(|error| DeliveryRetryError::MailboxRepository(Box::new(error)))?
            .is_some_and(|observation| {
                observation.hard_complete && observation.due_at_ms == u64::MAX
            })
        {
            return Ok(MailboxMaintenance::NotDue);
        }
        let resources = self
            .app
            .mailbox_resources
            .get(target.local_account)
            .map_err(|error| DeliveryRetryError::MailboxFetch(Box::new(error)))?;
        let catalog = self
            .app
            .mailbox_catalog()
            .map_err(|error| DeliveryRetryError::MailboxRepository(Box::new(error)))?;
        let opportunity = resources
            .fetch
            .begin_wait()
            .await
            .map_err(|error| DeliveryRetryError::MailboxFetch(Box::new(error)))?;
        let until = opportunity.deadline();
        let db = self.app.shared_store();
        let device = Arc::clone(&target.sender);
        let artifact = envelope.clone();
        let configured = Arc::clone(&catalog);
        let wake = match crate::supported_friend_content::mailbox_wake_class(
            envelope.kind,
            envelope.content_type.as_str(),
        ) {
            hub_core::push::PushWakeClass::NONE => Wake::NONE,
            hub_core::push::PushWakeClass::CALL => Wake::CALL,
            _ => Wake::MESSAGE,
        };
        let key = self
            .blocking(&resources, &opportunity, until, move || {
                packet(
                    &db,
                    &device,
                    &artifact,
                    |service| configured.pin(service).map(|pin| pin.service_key()),
                    now_ms,
                    wake,
                )
            })
            .await
            .inspect_err(|error| {
                if matches!(error, DeliveryRetryError::MailboxMaterialize(error)
                    if matches!(error.as_ref(), MaterializeError::Repository(MailboxError::PendingAuthority))) {
                    self.app.wake_mailbox_receive(target.local_account, crate::MailboxPollTrigger::Configuration);
                }
            })?;
        let runtime = ContactAttemptRuntime {
            #[cfg(test)]
            scripted: None,
            admission: &opportunity,
            store: self.app.shared_store(),
            device: Arc::clone(&target.sender),
            blocking: Arc::clone(&resources.setup),
            client: &resources.client,
            endpoint,
            catalog: &catalog,
            backoff: &resources.send_backoff,
        };
        let db = self.app.shared_store();
        let facts = SendOpportunity {
            now_ms,
            live_link: false,
            live_started_at_ms: Some(now_ms),
            authority_ready: 3,
        };
        let work = self
            .blocking(&resources, &opportunity, until, move || {
                let row = db
                    .mailbox()
                    .load_send(key)?
                    .ok_or(hub_store::mailbox::MailboxError::NotFound)?;
                next_work(&row.row, facts).map_err(MaterializeError::from)
            })
            .await?;
        let actions = work
            .into_iter()
            .filter(|work| {
                matches!(
                    work,
                    SendWork::Put(_) | SendWork::Status(_) | SendWork::StatusVariant { .. }
                )
            })
            .collect::<Vec<_>>();
        if actions.is_empty() {
            return Ok(MailboxMaintenance::NotDue);
        }
        let mut committed = false;
        let mut refused = false;
        // Why the last store did not keep the copy, for the log line below (no ids).
        let mut not_stored = "no answer".to_owned();
        let began = Instant::now();
        for (index, action) in actions.iter().copied().enumerate() {
            target.validate_current(self.app)?;
            self.validate_mailbox_packet_current(target, envelope)?;
            let end = store_turn_deadline(until, actions.len().saturating_sub(index))
                .map_err(|error| DeliveryRetryError::MailboxFetch(Box::new(error)))?;
            let facts = SendOpportunity {
                now_ms: now_ms
                    .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX)),
                ..facts
            };
            let attempt = async {
                #[cfg(test)]
                if let Some(hook) = &self.mailbox_submit_hook {
                    return runtime
                        .run_scripted(key, action, facts, end, Arc::clone(hook))
                        .await;
                }
                runtime.run(key, action, facts, end).await
            };
            let result = self.run_packet_network_attempt(envelope, attempt).await?;
            match result {
                Ok(report) => {
                    committed |= report.observation == Some(ContactObservation::Committed);
                    refused |= report.observation.is_none();
                    if report.observation == Some(ContactObservation::Gone) {
                        "the mailbox holds no copy".clone_into(&mut not_stored);
                    }
                    if report.reconcile.is_some() {
                        self.app.wake_account_sync_for_unverified_copy(key.account);
                        let _ = self.app.publish_state_invalidation(
                            key.account,
                            [crate::StateInvalidationScope::NetworkRoutes],
                        );
                    }
                }
                Err(error) => {
                    tracing::debug!(?error, "current contact mailbox attempt remains pending");
                    not_stored = error.to_string();
                }
            }
        }
        // One line per copy, never an id (m12): where offline delivery stops in a log export.
        if committed {
            tracing::info!(
                stores = actions.len(),
                "mailbox copy: acknowledged by the mailbox"
            );
            // The sender's tick reads custody from the delivery projection: reread it now, or
            // the screen keeps the clock until the peer's receipt (m12).
            let _ = self.app.publish_state_invalidation(
                key.account,
                [crate::StateInvalidationScope::Delivery {
                    peer_account_id: envelope.to_account,
                    delivery_id: envelope.delivery_id,
                }],
            );
        } else if refused {
            tracing::info!(
                stores = actions.len(),
                "mailbox copy: refused by the mailbox"
            );
        } else {
            tracing::info!(
                stores = actions.len(),
                reason = %not_stored,
                "mailbox copy: not stored yet; will retry"
            );
        }
        Ok(if committed {
            MailboxMaintenance::Acknowledged
        } else if refused {
            MailboxMaintenance::Refused
        } else {
            MailboxMaintenance::Failed
        })
    }
    async fn blocking<T: Send + 'static>(
        &self,
        resources: &Arc<AccountResources>,
        opportunity: &FetchOpportunity,
        deadline: Instant,
        work: impl FnOnce() -> Result<T, MaterializeError> + Send + 'static,
    ) -> Result<T, DeliveryRetryError> {
        let permit = timeout_at(deadline, Arc::clone(&resources.setup).acquire_owned())
            .await
            .map_err(|_| DeliveryRetryError::MailboxRouteStale)?
            .map_err(|_| DeliveryRetryError::CoordinationUnavailable)?;
        let lease = opportunity.lease();
        #[cfg(test)]
        if self.mailbox_submit_hook.is_some() {
            let (_permit, _lease) = (permit, lease);
            return work().map_err(|error| DeliveryRetryError::MailboxMaterialize(Box::new(error)));
        }
        timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                work()
            }),
        )
        .await
        .map_err(|_| DeliveryRetryError::MailboxRouteStale)?
        .map_err(|_| DeliveryRetryError::CoordinationUnavailable)?
        .map_err(|error| DeliveryRetryError::MailboxMaterialize(Box::new(error)))
    }
}

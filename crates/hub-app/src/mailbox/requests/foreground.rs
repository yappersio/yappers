//! Explicit account reconciliation drains local live/mailbox controls under shared original limits.
//! Wakes retain their separate small receive path; only verified nodes reach document/sibling state.
use super::{ControlError, ControlTurn, LiveControlRequest};
mod mailbox;
use crate::{
    HubApp,
    mailbox::{
        codes::verify_discovery,
        fetch::FetchOpportunity,
        request_admission::{RequestAdmission, admit_verified_request},
        resources::AccountResources,
    },
};
use hub_core::{
    codec::CanonicalBytes,
    ids::AccountId,
    mailbox::{request::RequestPlain, storage_types::client_ticket::ClientControlSemanticRow},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{IrohEndpoint, mailbox_catalog::MailboxCatalog};
use hub_store::mailbox::{MailboxError, requests::LiveRequestPage};
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};
#[cfg(test)]
mod tests;

/// One bounded control pass; publication is separate from acceptance or delivery.
#[derive(Default)]
pub struct ControlCompletion {
    /// Verified requests committed to their relationship documents in this pass.
    pub published: usize,
    /// Deferred known work needs another existing foreground opportunity.
    pub pending: bool,
    /// Earliest corrected local retry for retained staged controls.
    pub retry_at_ms: Option<u64>,
}

impl HubApp {
    pub(crate) fn wake_mailbox_receive(
        &self,
        account: AccountId,
        trigger: crate::MailboxPollTrigger,
    ) {
        if let Ok(resources) = self.mailbox_resources.get(account)
            && let Ok(wake) = resources.fetch_wake.lock()
            && let Some(wake) = wake.as_ref()
        {
            let _ = wake.trigger(trigger);
        }
    }
    /// Native foreground state gates stranger metadata; resuming wakes the existing account owner.
    /// Headless explicit foreground callers start enabled; notification callbacks never enable it.
    pub fn set_mailbox_foreground(&self, foreground: bool) {
        let previous = self
            .mailbox_foreground
            .swap(foreground, std::sync::atomic::Ordering::AcqRel);
        if foreground && let Ok(Some(identity)) = self.store().local_identity() {
            if !previous {
                self.recover_mailbox_setup(identity.account_id());
            }
            self.signal_mailbox_work(identity.account_id());
            self.wake_mailbox_receive(identity.account_id(), crate::MailboxPollTrigger::Foreground);
        }
    }
    /// Completes finite live/mailbox control work and publishes only fully verified requests.
    pub async fn complete_incoming_controls(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        account: AccountId,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<ControlCompletion, ControlError> {
        if !self
            .mailbox_foreground
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(ControlCompletion::default());
        }
        let resources = self
            .mailbox_resources
            .get(account)
            .map_err(|_| ControlError::Busy)?;
        let opportunity = resources
            .fetch
            .begin_wait()
            .await
            .map_err(|_| ControlError::Busy)?;
        let catalog = self.mailbox_catalog()?;
        let first = resources
            .next_control
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            % 2;
        let mut report = ControlCompletion::default();
        for turn in 0..2 {
            if !self
                .mailbox_foreground
                .load(std::sync::atomic::Ordering::Acquire)
                || Instant::now() >= opportunity.deadline()
            {
                break;
            }
            let result = if (first + turn) % 2 == 0 {
                self.complete_mailbox_turn(
                    endpoint,
                    &catalog,
                    &resources,
                    &opportunity,
                    Arc::clone(&device),
                )
                .await
            } else {
                self.complete_live_turn(
                    endpoint,
                    &catalog,
                    &resources,
                    &opportunity,
                    Arc::clone(&device),
                )
                .await
            };
            match result {
                Ok(completed) => {
                    report.published += completed.published;
                    report.pending |= completed.pending;
                    report.retry_at_ms = report
                        .retry_at_ms
                        .into_iter()
                        .chain(completed.retry_at_ms)
                        .min();
                }
                Err(error) => {
                    report.pending = true;
                    tracing::debug!(%error, "one foreground control arm remains pending");
                }
            }
        }
        Ok(report)
    }

    async fn complete_live_turn(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        catalog: &MailboxCatalog,
        resources: &Arc<AccountResources>,
        opportunity: &FetchOpportunity,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<ControlCompletion, ControlError> {
        let mut report = ControlCompletion::default();
        for _ in 0..16 {
            if !self
                .mailbox_foreground
                .load(std::sync::atomic::Ordering::Acquire)
                || Instant::now() >= opportunity.deadline()
            {
                break;
            }
            let page = self
                .live_control_page(resources, opportunity, endpoint, Arc::clone(&device))
                .await?;
            let more = page.after.is_some();
            report.pending |= more;
            *resources
                .live_after
                .lock()
                .map_err(|_| ControlError::Busy)? = page.after;
            for event in page.events {
                match timeout_at(
                    opportunity.deadline(),
                    self.complete_live_event(
                        endpoint,
                        catalog,
                        opportunity,
                        event,
                        Arc::clone(&device),
                    ),
                )
                .await
                {
                    Ok(Ok(true)) => report.published += 1,
                    Ok(Ok(false)) => report.pending = true,
                    Ok(Err(error)) => {
                        report.pending = true;
                        tracing::debug!(%error, "one live request remains pending foreground completion")
                    }
                    Err(_) => {
                        report.pending = true;
                        return Ok(report);
                    }
                }
            }
            if !more {
                break;
            }
        }
        Ok(report)
    }

    async fn live_control_page(
        self: &Arc<Self>,
        resources: &AccountResources,
        opportunity: &FetchOpportunity,
        endpoint: &IrohEndpoint,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<LiveRequestPage, ControlError> {
        let permit = timeout_at(
            opportunity.deadline(),
            Arc::clone(&resources.setup).acquire_owned(),
        )
        .await
        .map_err(|_| ControlError::Busy)?
        .map_err(|_| ControlError::Busy)?;
        let after = *resources
            .live_after
            .lock()
            .map_err(|_| ControlError::Busy)?;
        let store = self.shared_store();
        let account = opportunity.account();
        let endpoint = *endpoint.id().as_bytes();
        let lease = opportunity.lease();
        timeout_at(
            opportunity.deadline(),
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                let identity = store
                    .local_identity()?
                    .ok_or(MailboxError::PendingAuthority)?;
                if identity.account_id() != account
                    || identity.iroh_endpoint_id().as_bytes() != &endpoint
                {
                    return Err(MailboxError::StateChanged);
                }
                store.mailbox().check_current_device(account, &device)?;
                store.mailbox().live_request_events(account, after, 1)
            }),
        )
        .await
        .map_err(|_| ControlError::Busy)?
        .map_err(|_| ControlError::Blocking)?
        .map_err(ControlError::from)
    }

    async fn complete_live_event(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        catalog: &MailboxCatalog,
        opportunity: &FetchOpportunity,
        event: ClientControlSemanticRow,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<bool, ControlError> {
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        if now >= event.not_after {
            let store = self.shared_store();
            let lease = opportunity.lease();
            tokio::task::spawn_blocking(move || {
                let _lease = lease;
                store.mailbox().mark_live_request_handled(&event)
            })
            .await
            .map_err(|_| ControlError::Blocking)??;
            return Ok(false);
        }
        let request =
            hub_core::codec::decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
        if request.ext.direct_card.is_some() {
            let discovery = request.discovery();
            let invite = hub_core::friend_invite::FriendInvite::new(&discovery)
                .map_err(|_| ControlError::TrustBinding)?;
            crate::friend_code_resolution::import_friend_invite_on_endpoint(
                self,
                endpoint,
                event.account,
                &invite,
            )
            .await
            .map_err(|error| {
                tracing::debug!(%error, "direct request authority remains pending");
                ControlError::TrustBinding
            })?;
            let resources = self
                .mailbox_resources
                .get(event.account)
                .map_err(|_| ControlError::Busy)?;
            let permit = Arc::clone(&resources.setup)
                .try_acquire_owned()
                .map_err(|_| ControlError::Busy)?;
            let store = self.shared_store();
            let raw = event.clone();
            let lease = opportunity.lease();
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                let snapshot = store
                    .peer_governance()
                    .snapshot(raw.account, raw.peer)
                    .map_err(|_| MailboxError::PendingAuthority)?
                    .ok_or(MailboxError::PendingAuthority)?;
                let authority = hub_viewbase::ValidatedMailboxAuthority::validate(
                    raw.peer,
                    snapshot.operations,
                )
                .map_err(|_| MailboxError::PendingAuthority)?;
                let prepared =
                    store
                        .mailbox()
                        .prepare_live_control(&raw, authority, now, |_| None)?;
                store.mailbox().commit_live_control(prepared)
            })
            .await
            .map_err(|_| ControlError::Blocking)??;
            let admitted = admit_verified_request(
                Arc::clone(self),
                event,
                now,
                opportunity.lease(),
                Arc::clone(&device),
            )
            .await
            .map_err(Box::new)?;
            return Ok(matches!(admitted, RequestAdmission::Published { .. }));
        }
        let access = hub_crypto::mailbox::verify_peer_mailbox_access(
            request.sender,
            &request.mailbox()?.sender_bootstrap.decode()?,
            &request.mailbox()?.authority.decode()?,
        )
        .map_err(hub_store::mailbox::MailboxError::from)?;
        let scoped = catalog
            .with_peer_access(&access)
            .map_err(|_| ControlError::TrustBinding)?;
        let catalog = &scoped;
        let exact = CanonicalBytes::from_value(&request.discovery())?;
        let verified = verify_discovery(event.account, exact, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })
        .map_err(Box::new)?;
        let locator = verified.discovery()?.mailbox()?.authority.decode()?;
        let admission = self
            .mailbox_acquisition
            .enter_fetch_until(opportunity, event.peer)
            .await?;
        let resources = self
            .mailbox_resources
            .get(event.account)
            .map_err(|_| ControlError::Busy)?;
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let began = Instant::now();
        let sources = super::super::discovery::sources(
            &resources.client,
            endpoint,
            catalog,
            &locator,
            now,
            began,
            opportunity.deadline(),
        )
        .await;
        let turn = self
            .mailbox_control
            .opportunity_live(
                self.shared_store(),
                LiveControlRequest {
                    admission,
                    event: event.clone(),
                    now_ms: now.saturating_add(began.elapsed().as_millis() as u64),
                },
                &sources,
                |store| catalog.pin(store).map(|pin| pin.service_key()),
                &mut OsEntropy,
            )
            .await?;
        if !matches!(turn, ControlTurn::Installed) {
            return Ok(false);
        }
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let admitted = admit_verified_request(
            Arc::clone(self),
            event,
            now,
            opportunity.lease(),
            Arc::clone(&device),
        )
        .await
        .map_err(Box::new)?;
        Ok(matches!(admitted, RequestAdmission::Published { .. }))
    }
}

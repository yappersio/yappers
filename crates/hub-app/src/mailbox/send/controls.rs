//! Foreground controls and delivered-packet protection share exact contact attempts and admission.
//! Exact current copies resume after restart; decisions precede capability transport.
use crate::{
    HubApp,
    mailbox::send::{
        SendOpportunity, SendWork,
        attempt::{ContactAttemptError, ContactAttemptRuntime},
        next_work,
    },
};
use hub_core::{
    ids::AccountId,
    mailbox::{
        copy::{InnerKind, Wake},
        storage_types::client_send::DeliveryProgress,
    },
};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::mailbox::{
    MailboxError,
    send_intent::{SendKey, materialize_send},
};
use std::sync::Arc;
mod protection;
enum SendSource {
    Control(SendKey),
    Packet(Box<hub_core::packet::PacketEnvelope>),
    Deferred(Box<MailboxError>),
}
#[cfg(test)]
mod tests;

impl HubApp {
    /// Continues one exact control or delivered packet under a shared account opportunity.
    pub(crate) async fn complete_mailbox_sends(
        &self,
        endpoint: &IrohEndpoint,
        account: AccountId,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<Option<std::time::Duration>, ContactAttemptError> {
        let update_result = super::super::switching::stage_friend_update(
            self,
            &device,
            self.message_clock()
                .now_ms(hub_core::time::unix_now_ms_saturating()),
        );
        if let Err(error) = &update_result {
            tracing::debug!(%error,"mailbox friend update remains pending");
        }
        let update_retry = self
            .store()
            .mailbox()
            .next_mailbox_update(account)?
            .map(|_| {
                if update_result.is_err() {
                    std::time::Duration::from_secs(30)
                } else {
                    std::time::Duration::from_millis(
                        hub_store::mailbox::switching::MAILBOX_UPDATE_SPACING_MS,
                    )
                }
            });
        let resources = self
            .mailbox_resources
            .get(account)
            .map_err(|_| ContactAttemptError::Worker)?;
        let catalog = self.mailbox_catalog()?;
        let until = tokio::time::Instant::now() + crate::mailbox::fetch::MAX_FETCH_TIME;
        let permit = tokio::time::timeout_at(until, Arc::clone(&resources.setup).acquire_owned())
            .await
            .map_err(|_| ContactAttemptError::Deadline)?
            .map_err(|_| ContactAttemptError::Worker)?;
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let after = resources
            .control_send_after
            .lock()
            .map_err(|_| ContactAttemptError::Worker)?
            .clone();
        let from_the_start = after.is_none();
        let account_endpoint = *endpoint.id().as_bytes();
        let receipt_state = Arc::clone(&resources);
        let receipt_device = Arc::clone(&device);
        let receipt_catalog = Arc::clone(&catalog);
        let store = self.shared_store();
        let selected = tokio::time::timeout_at(
            until,
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let identity = store.local_identity()?.ok_or(MailboxError::StateChanged)?;
                if identity.account_id() != account
                    || identity.iroh_endpoint_id().as_bytes() != &account_endpoint
                {
                    return Err(MailboxError::StateChanged);
                }
                let receipt_due = receipt_state
                    .receipts
                    .lock()
                    .map_err(|_| MailboxError::StateChanged)?
                    .stage(&store, &receipt_device, &receipt_catalog, now);
                let receipt_due = match receipt_due {
                    Ok(due) => due,
                    Err(_) => {
                        tracing::debug!("one receipt batch remains pending");
                        Some(now.saturating_add(30_000))
                    }
                };
                let receipts_allowed = store.mailbox().receipt_emission_enabled(account)?;
                let page = store
                    .mailbox()
                    .due_sends(account, now, after.as_ref(), 16)?;
                let mut key = None;
                let mut continuation = page.next;
                for row in &page.rows {
                    if (row.kind == InnerKind::RECEIPT && receipts_allowed)
                        || (row.kind == InnerKind::PACKET
                            && row.hard_complete
                            && matches!(
                                row.progress,
                                DeliveryProgress::DELIVERED | DeliveryProgress::READ
                            ))
                        || (row.kind == InnerKind::TICKET_EXCHANGE
                            && (now >= hub_store::mailbox::send_intent::send_deadline(row)
                                || decision_ready(&store, row, now)?))
                    {
                        key = Some(SendKey::of(row));
                        continuation = Some(hub_store::mailbox::send_intent::due_send_cursor(row));
                        break;
                    }
                }
                let source = match key {
                    Some(key) if key.kind == InnerKind::PACKET => {
                        match protection::read(&store, key, now) {
                            Ok(packet) => packet.map(|packet| SendSource::Packet(Box::new(packet))),
                            Err(error) => Some(SendSource::Deferred(Box::new(error))),
                        }
                    }
                    Some(key) => Some(SendSource::Control(key)),
                    None => None,
                };
                Ok::<_, MailboxError>((
                    source,
                    continuation,
                    page.more || key.is_some(),
                    receipt_due,
                ))
            }),
        )
        .await
        .map_err(|_| ContactAttemptError::Deadline)?
        .map_err(|_| ContactAttemptError::Worker)??;
        *resources
            .control_send_after
            .lock()
            .map_err(|_| ContactAttemptError::Worker)? = if selected.2 { selected.1 } else { None };
        // A pass that went on behind the last send it took and met no other has only reached
        // the end of the round: the sends before it may still be due, and the next pass starts
        // over. Only a pass over the whole list says that none is.
        let round_ended = !selected.2 && !from_the_start;
        let sends_due = selected.2 || round_ended;
        // Only a change of whether sends are due is news for the routes: every route
        // invalidation reconciles the network and rearms parked Space dials, so one per pass
        // of a copy that keeps failing drove both every few seconds (tester log 2026-12-05).
        // The reconcile wakes this pass again, so taking a round's end for "none due" closed
        // the same loop: the whole network was reconciled every 4.7 s (tester log 2026-12-27).
        if !round_ended
            && resources
                .sends_due
                .swap(sends_due, std::sync::atomic::Ordering::AcqRel)
                != sends_due
        {
            let _ = self.publish_state_invalidation(
                account,
                [crate::StateInvalidationScope::NetworkRoutes],
            );
        }
        let Some(source) = selected.0 else {
            let retry = if sends_due {
                Some(std::time::Duration::from_secs(5))
            } else {
                selected
                    .3
                    .map(|at| std::time::Duration::from_millis(at.saturating_sub(now)))
            };
            return Ok(retry.into_iter().chain(update_retry).min());
        };
        let key = match source {
            SendSource::Control(key) => key,
            SendSource::Deferred(error) => return Err(ContactAttemptError::Repository(*error)),
            SendSource::Packet(packet) => {
                return Ok(Some(
                    protection::resume(self, endpoint, device, &packet, now, until).await,
                ));
            }
        };
        let opportunity = resources
            .fetch
            .begin_until(until)
            .await
            .map_err(|_| ContactAttemptError::Deadline)?;
        let runtime = ContactAttemptRuntime {
            #[cfg(test)]
            scripted: None,
            admission: &opportunity,
            store: self.shared_store(),
            device,
            blocking: Arc::clone(&resources.setup),
            client: &resources.client,
            endpoint,
            catalog: &catalog,
            backoff: &resources.send_backoff,
        };
        let facts = SendOpportunity {
            now_ms: now,
            live_link: false,
            live_started_at_ms: Some(now),
            authority_ready: 3,
        };
        let (actions, switch_update) = runtime
            .disk(opportunity.deadline(), move |store| {
                let actions = prepare(store, key, facts)?;
                let update = store
                    .mailbox()
                    .load_send(key)?
                    .is_some_and(|send| send.row.ext.mailbox_update.is_some());
                Ok((actions, update))
            })
            .await?;
        let actions = actions
            .into_iter()
            .filter(|work| {
                matches!(
                    work,
                    SendWork::Put(_) | SendWork::Status(_) | SendWork::StatusVariant { .. }
                )
            })
            .take(2)
            .collect::<Vec<_>>();
        let mut last = None;
        let began = tokio::time::Instant::now();
        for (index, action) in actions.iter().copied().enumerate() {
            let until = crate::mailbox::resources::store_turn_deadline(
                opportunity.deadline(),
                actions.len() - index,
            )
            .map_err(|_| ContactAttemptError::Deadline)?;
            let current = SendOpportunity {
                now_ms: facts
                    .now_ms
                    .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX)),
                ..facts
            };
            match runtime.run(key, action, current, until).await {
                Ok(report) if report.reconcile.is_some() => {
                    self.wake_account_sync_for_unverified_copy(account);
                    let _ = self.publish_state_invalidation(
                        account,
                        [crate::StateInvalidationScope::NetworkRoutes],
                    );
                }
                Ok(_) => {}
                Err(error) => last = Some(error),
            }
        }
        if let Some(error) = last {
            return Err(error);
        }
        Ok(Some(if switch_update {
            std::time::Duration::from_millis(
                hub_store::mailbox::switching::MAILBOX_UPDATE_SPACING_MS,
            )
        } else {
            std::time::Duration::from_secs(5)
        }))
    }
}

fn prepare(
    store: &hub_store::Store,
    key: SendKey,
    facts: SendOpportunity,
) -> Result<Vec<SendWork>, MailboxError> {
    let repo = store.mailbox();
    let mut row = repo.load_send(key)?.ok_or(MailboxError::NotFound)?;
    if facts.now_ms >= hub_store::mailbox::send_intent::send_deadline(&row.row) {
        let next = crate::mailbox::send::expire(&row.row, facts.now_ms)?;
        repo.transition_send(key, row.row.generation, &next)?;
        return Ok(Vec::new());
    }
    if row.row.kind == InnerKind::RECEIPT && !repo.receipt_emission_enabled(key.account)? {
        return Ok(Vec::new());
    }
    if row.row.kind == InnerKind::TICKET_EXCHANGE && !decision_ready(store, &row.row, facts.now_ms)?
    {
        return Ok(Vec::new());
    }
    if row.row.inner_hash.is_none() {
        let artifact = row.artifact.as_deref().ok_or(MailboxError::NotFound)?;
        let frozen = materialize_send(&row.row, artifact, None, facts.now_ms, Wake::NONE)?;
        row.row = repo.freeze_send(key, row.row.generation, &frozen)?;
    }
    row.row = super::epochs::refresh(store, key, facts.now_ms)?;
    next_work(&row.row, facts)
}

fn decision_ready(
    store: &hub_store::Store,
    row: &hub_core::mailbox::storage_types::client_send::ClientSendRow,
    now_ms: u64,
) -> Result<bool, MailboxError> {
    if let Some(generation) = row.ext.mailbox_update {
        if !store
            .mailbox()
            .mailbox_updates_started(row.account, generation)?
        {
            let owner = store
                .mailbox()
                .current_control_image(row.account)?
                .ok_or(MailboxError::PendingAuthority)?;
            for route in owner.row().own_authority.decode()?.routes.as_slice() {
                let store_id = route.decode()?.store.decode()?.store_id;
                let check = store
                    .mailbox()
                    .mailbox_check(row.account, store_id)?
                    .ok_or(MailboxError::PendingAuthority)?;
                if !check.confirmed
                    || !check.final_verification
                    || check.passed != 63
                    || check.cleanup_pending
                    || check.checked_at > now_ms
                    || now_ms.saturating_sub(check.checked_at) > 120_000
                {
                    return Ok(false);
                }
            }
        }
        return Ok(store
            .mailbox()
            .current_control_image(row.account)?
            .is_some_and(|owner| owner.row().authority_epoch == generation)
            && store
                .mailbox()
                .discovery_publication_confirmed(row.account)?);
    }
    let Some(predecessor) = row.ext.after_decision else {
        return Ok(false);
    };
    let Some(decision) = store.mailbox().load_send(SendKey {
        account: row.account,
        logical_id: predecessor,
        revision: 0,
        kind: InnerKind::PACKET,
    })?
    else {
        return Ok(false);
    };
    Ok(matches!(
        decision.row.progress,
        DeliveryProgress::SENT | DeliveryProgress::DELIVERED | DeliveryProgress::READ
    ))
}

//! Existing replay owners share the admitted account's original limits and key-change edge (I29).
use super::*;
use crate::mailbox::{fetch::FetchOpportunity, receive::QuarantineTrigger};
use hub_store::mailbox::{MailboxError, MailboxPool};

impl AccountMailboxFetch {
    pub(super) async fn replay_startup(
        &mut self,
        opportunity: &mut FetchOpportunity,
        report: &mut AccountFetchReport,
    ) -> Result<(), FetchError> {
        if self.parked_pending {
            let now = self
                .app
                .message_clock()
                .now_ms(hub_core::time::unix_now_ms_saturating());
            match self
                .parked
                .opportunity(
                    Arc::clone(&self.app),
                    Arc::clone(&self.device),
                    Vec::new(),
                    now,
                    opportunity,
                )
                .await
            {
                Ok(replayed) => {
                    self.parked_pending = replayed.more;
                    report.replay_issues += replayed.issues.len();
                }
                Err(MailboxError::Capacity(MailboxPool::Fetch)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        if self.receipts_pending {
            match self
                .receipts
                .opportunity(Arc::clone(&self.app), Arc::clone(&self.device), opportunity)
                .await
            {
                Ok(replayed) => {
                    self.receipts_pending = replayed.more;
                    report.replay_issues += replayed.issues.len();
                }
                Err(MailboxError::Capacity(MailboxPool::Fetch)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        report.replay_more |= self.parked_pending || self.receipts_pending;
        Ok(())
    }

    pub(super) async fn replay_quarantine(
        &mut self,
        opportunity: &mut FetchOpportunity,
        report: &mut AccountFetchReport,
    ) -> Result<(), FetchError> {
        if Instant::now() >= opportunity.deadline() {
            report.replay_more = true;
            return Ok(());
        }
        let resources = self.app.mailbox_resources.get(self.account)?;
        let permit = timeout_at(
            opportunity.deadline(),
            Arc::clone(&resources.setup).acquire_owned(),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)?;
        let (app, account, lease) = (Arc::clone(&self.app), self.account, opportunity.lease());
        let keys = timeout_at(
            opportunity.deadline(),
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                Ok::<_, MailboxError>((
                    app.store().mailbox().own_control_revision(account)?,
                    app.store().account_views().evidence_revision(account)?,
                ))
            }),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)??;
        let changed = self.last_keys != Some(keys);
        self.last_keys = Some(keys);
        self.parked_pending |= changed;
        self.receipts_pending |= changed;
        self.keys_pending |= changed;
        report.replay_more |= changed;
        let receiver = self.receiver.as_mut().ok_or(FetchError::Poisoned)?;
        let due = if self.keys_pending {
            QuarantineTrigger::KeysChanged
        } else {
            QuarantineTrigger::Due
        };
        let mut triggers = [due, QuarantineTrigger::FormatChanged];
        if self.format_pending {
            if self.format_first {
                triggers.swap(0, 1);
            }
            self.format_first = !self.format_first;
        }
        for trigger in triggers {
            if trigger == QuarantineTrigger::FormatChanged && !self.format_pending {
                continue;
            }
            let replayed = receiver
                .retry_quarantine_admitted(opportunity, trigger)
                .await?;
            match trigger {
                QuarantineTrigger::FormatChanged => self.format_pending = replayed.more,
                QuarantineTrigger::KeysChanged => self.keys_pending = replayed.more,
                QuarantineTrigger::Due => {}
            }
            report.replay_issues += replayed.issues.len();
            report.replay_more |= replayed.more;
            report.fetch.get_or_insert_with(FetchReport::empty).bodies += replayed.reevaluated;
            let now = self
                .app
                .message_clock()
                .now_ms(hub_core::time::unix_now_ms_saturating());
            if let Some(at) = replayed.next_retry_ms {
                let delay = at.saturating_sub(now).max(1000);
                report.retry_after_ms =
                    Some(report.retry_after_ms.map_or(delay, |old| old.min(delay)));
            }
        }
        Ok(())
    }
}

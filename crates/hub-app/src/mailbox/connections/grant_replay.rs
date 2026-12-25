//! Foreground repair replays bounded exact grant pages before authority publication.
//! Phone fetch only records hints; cursors retain the original account admission and source.
use super::*;
use crate::mailbox::resources::{AccountResources, GrantReplay};
use hub_core::{
    bounded::BoundedVec,
    mailbox::{
        grants::{GrantKind, GrantState},
        inbox::GrantResultState,
        replies::ControlState,
        requests::GrantBatch,
    },
};
use hub_store::mailbox::control::{GrantAcknowledgement, OwnGrantSnapshot, OwnerReconciliation};

impl SlotConnection {
    /// Repairs at most one roster and one grant page, never allocating a new opportunity.
    pub(crate) async fn reconcile_foreground(
        &mut self,
        opportunity: &mut FetchOpportunity,
        mut snapshot: Arc<OwnGrantSnapshot>,
        resources: &AccountResources,
        entropy: &mut impl EntropySource,
    ) -> Result<(OwnerReconciliation, bool), FetchError> {
        if !resources.fetch.owns(opportunity) {
            return Err(FetchError::Identity);
        }
        let mut action = self
            .observe_auth(opportunity, Arc::clone(&snapshot))
            .await?;
        let mut progressed = false;
        if matches!(
            action,
            OwnerReconciliation::ReplayRoster | OwnerReconciliation::Rebuilding
        ) {
            if self.republish_roster(opportunity, entropy).await?.state == ControlState::FENCED {
                return Err(FetchError::ControlFenced);
            }
            action = self
                .observe_auth(opportunity, Arc::clone(&snapshot))
                .await?;
        }
        if matches!(
            action,
            OwnerReconciliation::ReplayGrants | OwnerReconciliation::Rebuilding
        ) {
            let (finished, retired) = self
                .replay_page(opportunity, Arc::clone(&snapshot), resources, entropy)
                .await?;
            if !finished {
                return Ok((OwnerReconciliation::RefreshControl, false));
            }
            progressed = true;
            if retired {
                // A revoked or retired decision just left the ledger; the store holds
                // no row for it either, so the fresh digest is what marks it ready.
                let prepared = Arc::clone(&self.prepared);
                snapshot = self
                    .own_disk(opportunity, move |store, device| {
                        Ok(Arc::new(prepared.own_grant_snapshot(store, device)?))
                    })
                    .await?;
            }
            self.refresh_auth(opportunity, entropy).await?;
            action = self.observe_auth(opportunity, snapshot).await?;
            let (complete, differs) = resources
                .grant_replays
                .lock()
                .map_err(|_| FetchError::Poisoned)?
                .get(&self.prepared.store_id())
                .map_or((false, false), |cursor| {
                    (cursor.after.is_none(), cursor.differs)
                });
            action = match action {
                // This fresh Auth reply matched the exact roster, plan and control floor.
                OwnerReconciliation::ReplayGrants if complete || differs => {
                    OwnerReconciliation::GrantsDiffer
                }
                OwnerReconciliation::Rebuilding if complete => OwnerReconciliation::RefreshControl,
                action => action,
            };
        }
        if action == OwnerReconciliation::Ready {
            resources
                .grant_replays
                .lock()
                .map_err(|_| FetchError::Poisoned)?
                .remove(&self.prepared.store_id());
        }
        Ok((
            action,
            progressed
                && !matches!(
                    action,
                    OwnerReconciliation::RefreshControl | OwnerReconciliation::GrantsDiffer
                ),
        ))
    }

    async fn replay_page(
        &self,
        opportunity: &mut FetchOpportunity,
        snapshot: Arc<OwnGrantSnapshot>,
        resources: &AccountResources,
        entropy: &mut impl EntropySource,
    ) -> Result<(bool, bool), FetchError> {
        let source = self.prepared.store_id();
        let auth = self.reader.authentication_reply();
        let scope = (snapshot.digest(), auth.incarnation, auth.control_revision);
        let after = {
            let mut cursors = resources
                .grant_replays
                .lock()
                .map_err(|_| FetchError::Poisoned)?;
            if cursors.len() == 3 && !cursors.contains_key(&source) {
                return Err(FetchError::Busy);
            }
            let cursor = cursors.entry(source).or_insert(GrantReplay {
                scope,
                after: None,
                differs: false,
            });
            if cursor.scope != scope {
                *cursor = GrantReplay {
                    scope,
                    after: None,
                    differs: false,
                };
            }
            cursor.after.clone()
        };
        let prepared = Arc::clone(&self.prepared);
        let page = self
            .own_disk(opportunity, move |store, device| {
                prepared.grant_page(store, device, &snapshot, after.as_deref())
            })
            .await?;
        if page.updates.is_empty() {
            return Ok((false, false));
        }
        let request = GrantBatch {
            grants: BoundedVec::new(page.updates).map_err(|_| FetchError::Protocol)?,
            ext: Default::default(),
        };
        self.recheck(opportunity).await?;
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        let reply = opportunity
            .publish_grants(&self.reader, id, &request)
            .await?;
        let mut retired = false;
        let mut differs = false;
        for (sent, result) in request
            .grants
            .as_slice()
            .iter()
            .zip(reply.results.as_slice())
        {
            let result = result.decode()?;
            let (update, decision) = hub_core::mailbox::grants::inspect_decision(sent)?;
            let revision = decision.map_or(0, |value| value.0);
            // The store holds no row for this grant and its revision floor covers the sent
            // revision: the grant was revoked and dropped there (possibly by a sibling), so
            // the decision can never apply. The ledger drops its row and takes the floor. This
            // is also how a device whose floor lags (a restored device, or one that missed a
            // sibling's ledger) learns it: one round trip, after which its new grants start
            // above it. A grant composed below the floor in that window (an explicit
            // activation racing a sibling's revocation) is dropped here too; for a peer that
            // is still a live contact the next automatic refresh creates it again above the
            // floor.
            let acknowledgement =
                if result.state == GrantResultState::RETIRED && result.revision >= revision {
                    Some(GrantAcknowledgement::Retired(result.revision))
                } else if result.revision != revision
                    || !matches!(
                        result.state,
                        GrantResultState::APPLIED | GrantResultState::STALE
                    )
                {
                    // A sibling's newer decision for a contact or a wake: the store keeps it and
                    // only that sibling can bring it here. The other decisions still go out. A
                    // read grant or an opaque decision the store does not hold stops the replay,
                    // because the account authority record is read through one.
                    if decision.is_some()
                        && matches!(update.kind, GrantKind::WRITE | GrantKind::WAKE)
                        && matches!(
                            result.state,
                            GrantResultState::STALE | GrantResultState::CONFLICT
                        )
                        && result.revision >= revision
                    {
                        differs = true;
                        continue;
                    }
                    return Ok((false, retired));
                } else if result.state == GrantResultState::APPLIED
                    && decision.is_some_and(|(_, state)| state == GrantState::REVOKED)
                {
                    // The store drops a revoked row when it applies it; the ledger keeps it
                    // only until this acknowledgement.
                    Some(GrantAcknowledgement::Applied(result.revision))
                } else {
                    None
                };
            if let Some(acknowledgement) = acknowledgement {
                let account = self.account;
                let store_id = self.prepared.store_id();
                let (kind, id) = (update.kind, update.id);
                retired |= self
                    .own_disk(opportunity, move |store, _device| {
                        store.mailbox().retire_acknowledged_grant(
                            account,
                            store_id,
                            kind,
                            id,
                            acknowledgement,
                        )
                    })
                    .await?;
            }
        }
        let mut cursors = resources
            .grant_replays
            .lock()
            .map_err(|_| FetchError::Poisoned)?;
        if let Some(cursor) = cursors
            .get_mut(&source)
            .filter(|cursor| cursor.scope == scope)
        {
            cursor.after = page.after;
            cursor.differs |= differs;
        }
        Ok((true, retired))
    }
}

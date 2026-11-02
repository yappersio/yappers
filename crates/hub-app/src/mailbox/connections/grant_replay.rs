//! Foreground repair replays bounded exact grant pages before authority publication.
//! Phone fetch only records hints; cursors retain the original account admission and source.
use super::*;
use crate::mailbox::resources::{AccountResources, GrantReplay};
use hub_core::{
    bounded::BoundedVec,
    mailbox::{inbox::GrantResultState, replies::ControlState, requests::GrantBatch},
};
use hub_store::mailbox::control::{OwnGrantSnapshot, OwnerReconciliation};

impl SlotConnection {
    /// Repairs at most one roster and one grant page, never allocating a new opportunity.
    pub(crate) async fn reconcile_foreground(
        &mut self,
        opportunity: &mut FetchOpportunity,
        snapshot: Arc<OwnGrantSnapshot>,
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
            if !self
                .replay_page(opportunity, Arc::clone(&snapshot), resources, entropy)
                .await?
            {
                return Ok((OwnerReconciliation::RefreshControl, false));
            }
            progressed = true;
            self.refresh_auth(opportunity, entropy).await?;
            action = self.observe_auth(opportunity, snapshot).await?;
            let complete = resources
                .grant_replays
                .lock()
                .map_err(|_| FetchError::Poisoned)?
                .get(&self.prepared.store_id())
                .is_some_and(|cursor| cursor.after.is_none());
            if complete
                && matches!(
                    action,
                    OwnerReconciliation::ReplayGrants | OwnerReconciliation::Rebuilding
                )
            {
                action = OwnerReconciliation::RefreshControl;
            }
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
            progressed && action != OwnerReconciliation::RefreshControl,
        ))
    }

    async fn replay_page(
        &self,
        opportunity: &mut FetchOpportunity,
        snapshot: Arc<OwnGrantSnapshot>,
        resources: &AccountResources,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, FetchError> {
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
            let cursor = cursors
                .entry(source)
                .or_insert(GrantReplay { scope, after: None });
            if cursor.scope != scope {
                *cursor = GrantReplay { scope, after: None };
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
            return Ok(false);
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
        for (sent, result) in request
            .grants
            .as_slice()
            .iter()
            .zip(reply.results.as_slice())
        {
            let result = result.decode()?;
            let revision = hub_core::mailbox::grants::inspect_decision(sent)?
                .1
                .map_or(0, |value| value.0);
            if result.revision != revision
                || !matches!(
                    result.state,
                    GrantResultState::APPLIED | GrantResultState::STALE
                )
            {
                return Ok(false);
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
        }
        Ok(true)
    }
}

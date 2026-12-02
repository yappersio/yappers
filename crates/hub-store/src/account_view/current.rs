//! P-2: one account's current view as the fold holds it.
//!
//! Readers take the header and the peer rows directly: a whole-view read clones three `Arc`s, not
//! a materialised checkpoint. The canonical checkpoint shape is built only where a caller truly
//! needs it (backup, restore, export, the test oracle).

use std::{collections::BTreeMap, sync::Arc};

use hub_core::{
    account_view::{
        AccountViewCheckpoint, AccountViewHeader, AccountViewPeerRow, AccountViewState,
    },
    ids::AccountId,
    view::ContactView,
    wire::ContactState,
};

use super::rows;
use crate::StoreError;

/// One account's current view: its header and peer rows, behind shared `Arc`s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentAccountView {
    state: AccountViewState,
    header: Arc<AccountViewHeader>,
    peers: Arc<BTreeMap<AccountId, Arc<AccountViewPeerRow>>>,
    checkpoint: Option<Arc<AccountViewCheckpoint>>,
}

impl CurrentAccountView {
    pub(crate) fn new(
        state: AccountViewState,
        header: Arc<AccountViewHeader>,
        peers: Arc<BTreeMap<AccountId, Arc<AccountViewPeerRow>>>,
        checkpoint: Option<Arc<AccountViewCheckpoint>>,
    ) -> Self {
        Self {
            state,
            header,
            peers,
            checkpoint,
        }
    }

    /// M19 3.4: a view a reader built from the published rows and the rows of the peers that
    /// moved since, reduced without publishing them (SW-23: while a relationship publication
    /// holds its gate).
    pub fn unpublished(
        state: AccountViewState,
        header: Arc<AccountViewHeader>,
        peers: Arc<BTreeMap<AccountId, Arc<AccountViewPeerRow>>>,
    ) -> Self {
        Self::new(state, header, peers, None)
    }

    pub fn account_id(&self) -> AccountId {
        self.header.account_id
    }

    pub fn state(&self) -> &AccountViewState {
        &self.state
    }

    pub fn header(&self) -> &AccountViewHeader {
        &self.header
    }

    pub fn header_arc(&self) -> Arc<AccountViewHeader> {
        Arc::clone(&self.header)
    }

    /// The peer rows of the view.
    pub fn peers(&self) -> &BTreeMap<AccountId, Arc<AccountViewPeerRow>> {
        &self.peers
    }

    /// `peer`'s row while the view holds one.
    pub fn peer(&self, peer: AccountId) -> Option<&AccountViewPeerRow> {
        self.peers.get(&peer).map(Arc::as_ref)
    }

    /// `peer`'s contact while the view holds one.
    pub fn contact(&self, peer: AccountId) -> Option<&ContactView> {
        self.peer(peer).and_then(|row| row.contact.as_ref())
    }

    /// `peer`'s governance frontier as a materialized checkpoint states it: a row without one
    /// stands for the empty frontier of a peer whose authority has not arrived yet.
    pub fn peer_governance(
        &self,
        peer: AccountId,
    ) -> Result<
        Option<hub_core::peer_governance::PeerGovernanceFrontier>,
        crate::AccountViewCheckpointStoreError,
    > {
        let Some(row) = self.peers.get(&peer) else {
            return Ok(None);
        };
        match &row.peer_governance {
            Some(frontier) => Ok(Some(frontier.clone())),
            None => rows::empty_peer_frontier(self.header.account_id, peer)
                .map(Some)
                .map_err(crate::AccountViewCheckpointStoreError::Store),
        }
    }

    /// Every contact the view holds, in peer order.
    pub fn contacts(&self) -> impl Iterator<Item = &ContactView> {
        self.peers.values().filter_map(|row| row.contact.as_ref())
    }

    /// Every accepted contact, in peer order.
    pub fn accepted_contacts(&self) -> impl Iterator<Item = AccountId> + '_ {
        self.contacts()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
    }

    pub fn profile(&self) -> Option<&hub_core::view::ProfileView> {
        self.header.profile.as_ref()
    }

    pub fn space_directory(&self) -> &hub_core::view::SpaceDirectoryViews {
        &self.header.space_directory
    }

    pub fn manifest(&self) -> &hub_core::manifest::DeviceManifest {
        &self.header.manifest
    }

    /// Builds the canonical checkpoint shape, for a caller that needs the whole body.
    pub fn materialize_checkpoint(&self) -> Result<AccountViewCheckpoint, StoreError> {
        match &self.checkpoint {
            Some(checkpoint) => Ok(checkpoint.as_ref().clone()),
            None => rows::materialize(&self.header, &self.peers),
        }
    }

    /// The cached checkpoint of these rows, when one is warm.
    pub fn cached_checkpoint(&self) -> Option<Arc<AccountViewCheckpoint>> {
        self.checkpoint.clone()
    }
}

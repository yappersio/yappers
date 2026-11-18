//! P-2: the in-memory account-view fold.
//!
//! Per account it keeps the header and the peer rows, stamped with the persisted state row. A
//! publication patches the fold under the provenance lock it already holds; a touch does not
//! reach it, so the next read notices the state row moved and reloads once. A cold start loads
//! the rows lazily, one scan per account.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::{
    account_view::{
        AccountDocumentFrontiers, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
        AccountViewHeader, AccountViewPeerRow, AccountViewState, ContactViews,
        TrustedRelationshipLaneHeads, derive_account_view_id,
    },
    ids::AccountId,
};
use redb::ReadableDatabase;

use crate::StoreError;

use super::rows;

/// The validated rows one account's fold holds.
#[derive(Clone)]
pub(crate) struct FoldSnapshot {
    pub(crate) state: AccountViewState,
    pub(crate) header: Option<Arc<AccountViewHeader>>,
    pub(crate) peers: BTreeMap<AccountId, Arc<AccountViewPeerRow>>,
    /// The materialised checkpoint of these rows, rebuilt lazily per view revision.
    pub(crate) checkpoint: Option<Arc<hub_core::account_view::AccountViewCheckpoint>>,
    /// False when the state's counters or sum did not describe the rows: no header is trusted.
    pub(crate) valid: bool,
}

impl FoldSnapshot {
    fn empty(account_id: AccountId) -> Self {
        Self {
            state: AccountViewState::empty(account_id),
            header: None,
            peers: BTreeMap::new(),
            checkpoint: None,
            valid: true,
        }
    }
}

#[derive(Clone)]
struct FoldEntry {
    snapshot: FoldSnapshot,
}

#[cfg(any(test, feature = "test-support"))]
static PATCH_FAILURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Test-only: how many cached-checkpoint patches fell back to materialisation.
#[cfg(any(test, feature = "test-support"))]
pub fn take_patch_failures_for_test() -> usize {
    PATCH_FAILURES.swap(0, std::sync::atomic::Ordering::AcqRel)
}

/// The process-local fold of every account's published rows.
#[derive(Default)]
pub struct AccountViewFold {
    entries: Mutex<BTreeMap<AccountId, FoldEntry>>,
}

/// What a publication changed in the fold.
pub enum HeaderPatch {
    Unchanged,
    Replaced(Arc<AccountViewHeader>),
    Removed,
}

impl AccountViewFold {
    /// The account's fold as the persisted state now stands; a publication stamp reloads once,
    /// while a touch only moves the stamp: its rows are still the published ones.
    pub(crate) fn snapshot(
        &self,
        database: &redb::Database,
        account_id: AccountId,
    ) -> Result<FoldSnapshot, StoreError> {
        let read = database.begin_read()?;
        let state = rows::state_or_empty(&read, account_id)?;
        {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = entries.get_mut(&account_id)
                && entry.snapshot.state.view_revision == state.view_revision
            {
                if entry.snapshot.state == state {
                    return Ok(entry.snapshot.clone());
                }
                if entry.snapshot.state.account_touch != state.account_touch {
                    entry.snapshot.header = rows::read_header(&read, account_id)?.map(Arc::new);
                    entry.snapshot.checkpoint = None;
                }
                entry.snapshot.state = state;
                return Ok(entry.snapshot.clone());
            }
        }
        let snapshot = load_snapshot(&read, account_id, state)?;
        self.store(account_id, snapshot.clone());
        Ok(snapshot)
    }

    /// Patches the fold with a committed publication, never moving a stamp backwards.
    pub fn patch(
        &self,
        account_id: AccountId,
        state: AccountViewState,
        header: HeaderPatch,
        peers: Vec<(AccountId, Option<Arc<AccountViewPeerRow>>)>,
    ) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = entries.entry(account_id).or_insert_with(|| FoldEntry {
            snapshot: FoldSnapshot::empty(account_id),
        });
        if entry.snapshot.state.view_revision > state.view_revision {
            return;
        }
        entry.snapshot.state = state;
        entry.snapshot.valid = true;
        match header {
            HeaderPatch::Unchanged => {
                if let Some(cached) = entry.snapshot.checkpoint.take() {
                    entry.snapshot.checkpoint =
                        patch_checkpoint_peers(&cached, &peers).map(Arc::new);
                    #[cfg(any(test, feature = "test-support"))]
                    if entry.snapshot.checkpoint.is_none() {
                        PATCH_FAILURES.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    }
                }
            }
            HeaderPatch::Replaced(header) => {
                entry.snapshot.header = Some(header);
                entry.snapshot.checkpoint = None;
            }
            HeaderPatch::Removed => {
                entry.snapshot.header = None;
                entry.snapshot.checkpoint = None;
            }
        }
        for (peer_account, row) in peers {
            match row {
                Some(row) => {
                    entry.snapshot.peers.insert(peer_account, row);
                }
                None => {
                    entry.snapshot.peers.remove(&peer_account);
                }
            }
        }
    }

    /// Keeps a materialised checkpoint for the current rows.
    pub(crate) fn cache_checkpoint(
        &self,
        account_id: AccountId,
        state: &AccountViewState,
        checkpoint: Arc<hub_core::account_view::AccountViewCheckpoint>,
    ) {
        if let Some(entry) = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&account_id)
            && entry.snapshot.state == *state
        {
            entry.snapshot.checkpoint = Some(checkpoint);
        }
    }

    fn store(&self, account_id: AccountId, snapshot: FoldSnapshot) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account_id, FoldEntry { snapshot });
    }
}

/// Applies one publication's peer rows to a cached checkpoint, so a peer-only publication keeps
/// the whole-view read cheap. `None` sends the caller back to the row materialisation.
fn patch_checkpoint_peers(
    cached: &AccountViewCheckpoint,
    updates: &[(AccountId, Option<Arc<AccountViewPeerRow>>)],
) -> Option<AccountViewCheckpoint> {
    let mut checkpoint = cached.clone();
    for (peer_account, row) in updates {
        let contact = row.as_deref().and_then(|row| row.contact.clone());
        let mut contacts = checkpoint.snapshot.id_body.contacts.as_slice().to_vec();
        match contact {
            Some(contact) => {
                match contacts.binary_search_by_key(peer_account, |c| c.peer_account) {
                    Ok(index) => contacts[index] = contact,
                    Err(index) => contacts.insert(index, contact),
                }
            }
            None => {
                if let Ok(index) = contacts.binary_search_by_key(peer_account, |c| c.peer_account) {
                    contacts.remove(index);
                }
            }
        }
        checkpoint.snapshot.id_body.contacts = ContactViews::new(contacts).ok()?;
        let mut heads = checkpoint
            .snapshot
            .id_body
            .relationship_heads
            .as_slice()
            .to_vec();
        heads.retain(|head| {
            head.event_account != *peer_account && head.peer_account != *peer_account
        });
        if let Some(row) = row {
            heads.extend(row.relationship_heads.as_slice().iter().cloned());
        }
        heads.sort_by_key(|head| {
            (
                head.event_account,
                head.peer_account,
                head.device_id,
                head.device_generation,
            )
        });
        checkpoint.snapshot.id_body.relationship_heads =
            TrustedRelationshipLaneHeads::new(heads).ok()?;
        let mut documents = checkpoint.frontier.documents.as_slice().to_vec();
        documents.retain(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .is_none_or(|relationship| relationship.peer_account != *peer_account)
        });
        if let Some(document) = row.as_deref().and_then(|row| row.document.clone()) {
            documents.push(document);
        }
        documents.sort_by_key(|document| document.document_id);
        checkpoint.frontier.documents = AccountDocumentFrontiers::new(documents).ok()?;
        let mut frontiers = checkpoint.frontier.peer_governance.as_slice().to_vec();
        frontiers.retain(|frontier| frontier.peer_account != *peer_account);
        if let Some(row) = row {
            frontiers.push(match &row.peer_governance {
                Some(frontier) => frontier.clone(),
                None => rows::empty_peer_frontier(checkpoint.account_id, *peer_account).ok()?,
            });
        }
        frontiers.sort_by_key(|frontier| frontier.peer_account);
        checkpoint.frontier.peer_governance =
            AccountPeerGovernanceFrontiers::new(frontiers).ok()?;
    }
    checkpoint.snapshot.view_id = derive_account_view_id(&checkpoint.snapshot.id_body).ok()?;
    checkpoint.validate_integrity().ok()?;
    Some(checkpoint)
}

fn load_snapshot(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    state: AccountViewState,
) -> Result<FoldSnapshot, StoreError> {
    let peers = rows::peer_map(read, account_id)?
        .into_iter()
        .map(|(peer, row)| (peer, Arc::new(row)))
        .collect::<BTreeMap<_, _>>();
    let header = rows::read_header(read, account_id)?;
    let valid = match (header.as_ref(), rows::read_state(read, account_id)?) {
        (Some(_), Some(state)) => {
            let plain = peers
                .iter()
                .map(|(peer, row)| (*peer, row.as_ref().clone()))
                .collect::<BTreeMap<_, _>>();
            rows::validate_state_rows(&state, &plain).is_ok()
        }
        (None, _) => true,
        (Some(_), None) => false,
    };
    // A header whose state no longer describes the rows is not trusted: the next refresh
    // rebuilds the account part, and a state with no applied local dependency widens it to
    // every peer.
    let mut state = state;
    let header = if valid {
        header.map(Arc::new)
    } else {
        state.local_dep = [0; 32];
        state.header_hash = [0; 32];
        None
    };
    let checkpoint = match (valid, header.as_ref()) {
        (true, Some(header)) => {
            let plain = peers
                .iter()
                .map(|(peer, row)| (*peer, row.as_ref().clone()))
                .collect::<BTreeMap<_, _>>();
            rows::materialize(header, &plain).ok().map(Arc::new)
        }
        _ => None,
    };
    Ok(FoldSnapshot {
        state,
        header,
        peers,
        checkpoint,
        valid,
    })
}

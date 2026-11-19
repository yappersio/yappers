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
    account_view::{AccountViewHeader, AccountViewPeerRow, AccountViewState},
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
    pub(crate) peers: Arc<BTreeMap<AccountId, Arc<AccountViewPeerRow>>>,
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
            peers: Arc::new(BTreeMap::new()),
            checkpoint: None,
            valid: true,
        }
    }
}

#[derive(Clone)]
struct FoldEntry {
    snapshot: FoldSnapshot,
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
        // A publication commits before it patches. Two publications can commit in one order and
        // reach here in the other, and each patch carries only the peers its own publication
        // rebuilt, so applying an older one would stamp the fold with a state it does not
        // describe. Drop the entry instead: the next snapshot reloads every row from redb.
        if entries.get(&account_id).is_some_and(|entry| {
            entry.snapshot.state.view_revision > state.view_revision
                || entry.snapshot.state.view_revision == state.view_revision
                    && entry.snapshot.state != state
        }) {
            entries.remove(&account_id);
            return;
        }
        let entry = entries.entry(account_id).or_insert_with(|| FoldEntry {
            snapshot: FoldSnapshot::empty(account_id),
        });
        entry.snapshot.state = state;
        entry.snapshot.valid = true;
        match header {
            HeaderPatch::Unchanged => {
                // A peer publication invalidates the whole-view checkpoint; whole-view readers
                // take the rows, and only an explicit materialisation rebuilds it.
                entry.snapshot.checkpoint = None;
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
        if !peers.is_empty() {
            let rows = Arc::make_mut(&mut entry.snapshot.peers);
            for (peer_account, row) in peers {
                match row {
                    Some(row) => {
                        rows.insert(peer_account, row);
                    }
                    None => {
                        rows.remove(&peer_account);
                    }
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

    /// Test-only: whether anything besides the fold holds the account's peer map, which would
    /// make the next one-row patch copy every entry.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn peers_shared_for_test(&self, account_id: AccountId) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account_id)
            .is_some_and(|entry| Arc::strong_count(&entry.snapshot.peers) > 1)
    }

    fn store(&self, account_id: AccountId, snapshot: FoldSnapshot) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account_id, FoldEntry { snapshot });
    }
}

fn load_snapshot(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    state: AccountViewState,
) -> Result<FoldSnapshot, StoreError> {
    let peers = Arc::new(
        rows::peer_map(read, account_id)?
            .into_iter()
            .map(|(peer, row)| (peer, Arc::new(row)))
            .collect::<BTreeMap<_, _>>(),
    );
    let header = rows::read_header(read, account_id)?;
    let valid = match (header.as_ref(), rows::read_state(read, account_id)?) {
        (Some(_), Some(state)) => rows::validate_state_rows(
            &state,
            &peers
                .iter()
                .map(|(peer, row)| (*peer, row.as_ref().clone()))
                .collect(),
        )
        .is_ok(),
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
        (true, Some(header)) => rows::materialize(header, &peers).ok().map(Arc::new),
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

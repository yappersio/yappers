//! P-2: the account-view rows -- header, state, per-peer rows and the dirty marks -- and the
//! fold that turns them back into the canonical [`AccountViewCheckpoint`].
//!
//! A row is device-local and never a wire body. `row_hash` covers a peer row's body and the
//! state's `peers_acc` sums the row hashes, so a cold fold checks the set it read without
//! rehashing every relationship. The header holds everything that is not per peer; the peer rows
//! hold the relationship halves.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    account_view::{
        AccountDocumentFrontiers, AccountEvidenceFrontier, AccountGovernanceHeads,
        AccountPeerGovernanceFrontiers, AccountViewCheckpoint, AccountViewHeader,
        AccountViewIdBody, AccountViewPeerRow, AccountViewRetirementFrontier, AccountViewSnapshot,
        AccountViewState, ContactViews, TrustedRelationshipLaneHeads,
        derive_account_view_header_hash, derive_account_view_id, derive_view_root,
        wrapping_add_256,
    },
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    peer_governance::{
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    wire::{ContactState, WireVersion},
};
use redb::ReadableTable;

use crate::{StoreError, schema};

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Logical bytes of the account-view rows written since the last call.
    static VIEW_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many logical row bytes account-view publications wrote since the last call.
#[cfg(any(test, feature = "test-support"))]
pub fn take_account_view_bytes_for_test() -> usize {
    VIEW_BYTES.with(|bytes| bytes.replace(0))
}

fn note_view_bytes(_bytes: usize) {
    #[cfg(any(test, feature = "test-support"))]
    VIEW_BYTES.with(|total| total.set(total.get() + _bytes));
}

/// The header and state row key: the account.
pub(crate) fn header_key(account_id: AccountId) -> [u8; 32] {
    *account_id.as_bytes()
}

/// The peer and dirty-mark key: the account, then the peer.
pub(crate) fn peer_key(account_id: AccountId, peer_account: AccountId) -> [u8; 64] {
    let mut key = [0; 64];
    key[..32].copy_from_slice(account_id.as_bytes());
    key[32..].copy_from_slice(peer_account.as_bytes());
    key
}

/// The peer a 64-byte peer key names after checking its account half.
fn decode_peer_key(key: &[u8], account_id: AccountId) -> Result<AccountId, StoreError> {
    let (key_account, peer) = key
        .split_at_checked(32)
        .filter(|_| key.len() == 64)
        .ok_or(StoreError::Corrupt("account-view peer key is invalid"))?;
    if key_account != account_id.as_bytes() {
        return Err(StoreError::Corrupt(
            "account-view peer key names another account",
        ));
    }
    <[u8; 32]>::try_from(peer)
        .map(AccountId::from_bytes)
        .map_err(|_| StoreError::Corrupt("account-view peer key is invalid"))
}

pub(crate) fn read_header(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<AccountViewHeader>, StoreError> {
    decode_optional(
        read.open_table(schema::ACCOUNT_VIEW_HEADER)?
            .get(header_key(account_id).as_slice())?
            .map(|value| value.value().to_vec()),
        "account-view header",
    )
}

pub(crate) fn read_state(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<AccountViewState>, StoreError> {
    decode_optional(
        read.open_table(schema::ACCOUNT_VIEW_STATE)?
            .get(header_key(account_id).as_slice())?
            .map(|value| value.value().to_vec()),
        "account-view state",
    )
}

pub(crate) fn read_peer_row(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<Option<AccountViewPeerRow>, StoreError> {
    decode_optional(
        read.open_table(schema::ACCOUNT_VIEW_PEERS)?
            .get(peer_key(account_id, peer_account).as_slice())?
            .map(|value| value.value().to_vec()),
        "account-view peer row",
    )
}

pub(crate) fn read_dirty_mark(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<Option<u64>, StoreError> {
    read.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?
        .get(peer_key(account_id, peer_account).as_slice())?
        .map(|value| decode_dirty_value(value.value()))
        .transpose()
}

/// [`read_dirty_mark`] inside a write transaction.
pub(crate) fn read_dirty_mark_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<Option<u64>, StoreError> {
    write
        .open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?
        .get(peer_key(account_id, peer_account).as_slice())?
        .map(|value| decode_dirty_value(value.value()))
        .transpose()
}

/// [`read_peer_row`] inside a write transaction.
pub(crate) fn read_peer_row_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<Option<AccountViewPeerRow>, StoreError> {
    decode_optional(
        write
            .open_table(schema::ACCOUNT_VIEW_PEERS)?
            .get(peer_key(account_id, peer_account).as_slice())?
            .map(|value| value.value().to_vec()),
        "account-view peer row",
    )
}

fn decode_dirty_value(value: &[u8]) -> Result<u64, StoreError> {
    <[u8; 8]>::try_from(value)
        .map(u64::from_be_bytes)
        .map_err(|_| StoreError::Corrupt("account-view dirty mark is invalid"))
}

/// Every dirty mark of the account, in peer order.
pub(crate) fn dirty_peers(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Vec<(AccountId, u64)>, StoreError> {
    let table = read.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?;
    let start = peer_key(account_id, AccountId::from_bytes([0; 32]));
    let end = peer_key(account_id, AccountId::from_bytes([u8::MAX; 32]));
    let mut marks = Vec::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        marks.push((
            decode_peer_key(key.value(), account_id)?,
            decode_dirty_value(value.value())?,
        ));
    }
    #[cfg(any(test, feature = "test-support"))]
    super::record_dirty_peer_visits_for_test(marks.len());
    Ok(marks)
}

/// Every peer row of the account, in peer order.
pub(crate) fn peer_rows(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Vec<(AccountId, AccountViewPeerRow)>, StoreError> {
    let table = read.open_table(schema::ACCOUNT_VIEW_PEERS)?;
    let start = peer_key(account_id, AccountId::from_bytes([0; 32]));
    let end = peer_key(account_id, AccountId::from_bytes([u8::MAX; 32]));
    let mut rows = Vec::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let peer_account = decode_peer_key(key.value(), account_id)?;
        let row = decode_canonical_body::<AccountViewPeerRow>(value.value())
            .map_err(|_| StoreError::Corrupt("account-view peer row is invalid"))?;
        row.validate_shape()
            .map_err(|_| StoreError::Corrupt("account-view peer row is invalid"))?;
        if row.account_id != account_id || row.peer_account != peer_account {
            return Err(StoreError::Corrupt(
                "account-view peer row names another account or peer",
            ));
        }
        rows.push((peer_account, row));
    }
    Ok(rows)
}

/// The peer rows the state's sum and counters describe, or an error naming the first mismatch.
pub(crate) fn validate_state_rows(
    state: &AccountViewState,
    peers: &BTreeMap<AccountId, AccountViewPeerRow>,
) -> Result<(), StoreError> {
    let mut contact_count = 0_u32;
    let mut lane_head_count = 0_u32;
    let mut live_friend_slots = 0_u32;
    let mut pending_inbound_count = 0_u32;
    let mut peers_acc = [0_u8; 32];
    for row in peers.values() {
        contact_count = contact_count.saturating_add(u32::from(row.contact.is_some()));
        lane_head_count = lane_head_count.saturating_add(row.relationship_heads.len() as u32);
        live_friend_slots = live_friend_slots.saturating_add(u32::from(row.is_live_friend_slot()));
        pending_inbound_count =
            pending_inbound_count.saturating_add(u32::from(row.pending_inbound));
        peers_acc = wrapping_add_256(peers_acc, row.row_hash);
    }
    if state.contact_count != contact_count
        || state.lane_head_count != lane_head_count
        || state.live_friend_slots != live_friend_slots
        || state.pending_inbound_count != pending_inbound_count
        || state.peer_count != peers.len() as u32
        || state.peers_acc != peers_acc
    {
        return Err(StoreError::Corrupt(
            "account-view state counters do not match the peer rows",
        ));
    }
    Ok(())
}

/// Builds the state that describes `peers` under `header`, keeping the three revisions.
pub(crate) fn state_for_rows(
    account_id: AccountId,
    view_revision: u64,
    account_touch: u64,
    dirty_sequence: u64,
    header: &AccountViewHeader,
    peers: &BTreeMap<AccountId, AccountViewPeerRow>,
) -> AccountViewState {
    let mut contact_count = 0_u32;
    let mut lane_head_count = 0_u32;
    let mut live_friend_slots = 0_u32;
    let mut pending_inbound_count = 0_u32;
    let mut peers_acc = [0_u8; 32];
    for row in peers.values() {
        contact_count = contact_count.saturating_add(u32::from(row.contact.is_some()));
        lane_head_count = lane_head_count.saturating_add(row.relationship_heads.len() as u32);
        live_friend_slots = live_friend_slots.saturating_add(u32::from(row.is_live_friend_slot()));
        pending_inbound_count =
            pending_inbound_count.saturating_add(u32::from(row.pending_inbound));
        peers_acc = wrapping_add_256(peers_acc, row.row_hash);
    }
    let header_hash = derive_account_view_header_hash(header);
    AccountViewState {
        version: WireVersion::new(),
        account_id,
        view_revision,
        account_touch,
        dirty_sequence,
        contact_count,
        lane_head_count,
        live_friend_slots,
        pending_inbound_count,
        peer_count: peers.len() as u32,
        header_hash,
        local_dep: header.local_dep,
        peers_acc,
        view_root: derive_view_root(&header_hash, &peers_acc),
    }
}

/// Materialises the canonical checkpoint the rows stand for. The caller has already established
/// that the header exists and no peer is dirty.
pub(crate) fn materialize(
    header: &AccountViewHeader,
    peers: &std::collections::BTreeMap<AccountId, std::sync::Arc<AccountViewPeerRow>>,
) -> Result<AccountViewCheckpoint, StoreError> {
    let account_id = header.account_id;
    let mut documents = header.documents.as_slice().to_vec();
    let mut contacts = Vec::new();
    let mut relationship_heads = Vec::new();
    let mut peer_governance = Vec::new();
    for (peer_account, row) in peers {
        if row.account_id != account_id || row.peer_account != *peer_account {
            return Err(StoreError::Corrupt(
                "account-view peer row names another account or peer",
            ));
        }
        if let Some(document) = &row.document {
            documents.push(document.clone());
        }
        if let Some(contact) = &row.contact {
            contacts.push(contact.clone());
        }
        relationship_heads.extend(row.relationship_heads.as_slice().iter().cloned());
        peer_governance.push(match &row.peer_governance {
            Some(frontier) => frontier.clone(),
            None => empty_peer_frontier(account_id, *peer_account)?,
        });
    }
    documents.sort_by_key(|document| document.document_id);
    if documents
        .windows(2)
        .any(|pair| pair[0].document_id == pair[1].document_id)
    {
        return Err(StoreError::Corrupt("account-view documents are not unique"));
    }
    relationship_heads.sort_by_key(|head| {
        (
            head.event_account,
            head.peer_account,
            head.device_id,
            head.device_generation,
        )
    });
    contacts.sort_by_key(|contact| contact.peer_account);
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id,
        manifest: header.manifest.clone(),
        source_heads: header.source_heads.clone(),
        relationship_heads: TrustedRelationshipLaneHeads::new(relationship_heads).map_err(
            |_| StoreError::Corrupt("account-view relationship heads exceed their bound"),
        )?,
        profile: header.profile.clone(),
        contacts: ContactViews::new(contacts)
            .map_err(|_| StoreError::Corrupt("account-view contacts exceed their bound"))?,
        space_directory: header.space_directory.clone(),
    };
    let snapshot = AccountViewSnapshot {
        version: WireVersion::new(),
        view_id: derive_account_view_id(&id_body)
            .map_err(|_| StoreError::Corrupt("account-view id body is invalid"))?,
        id_body,
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id,
            governance_heads: AccountGovernanceHeads::new(
                header.governance_heads.as_slice().to_vec(),
            )
            .map_err(|_| StoreError::Corrupt("account-view governance heads exceed their bound"))?,
            source_heads: header.source_heads.clone(),
            documents: AccountDocumentFrontiers::new(documents).map_err(|_| {
                StoreError::Corrupt("account-view document frontiers exceed their bound")
            })?,
            peer_governance: AccountPeerGovernanceFrontiers::new(peer_governance).map_err(
                |_| {
                    StoreError::Corrupt("account-view peer-governance frontiers exceed their bound")
                },
            )?,
        },
        snapshot,
    };
    checkpoint
        .validate_integrity()
        .map_err(|_| StoreError::Corrupt("account-view rows materialise an invalid view"))?;
    Ok(checkpoint)
}

/// The empty peer frontier the checkpoint uses for a reserved peer with no authority yet.
pub(crate) fn empty_peer_frontier(
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<PeerGovernanceFrontier, StoreError> {
    let body = PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, Vec::new())
        .map_err(|_| StoreError::Corrupt("peer-governance set hash body is invalid"))?;
    Ok(PeerGovernanceFrontier {
        version: WireVersion::new(),
        local_account,
        peer_account,
        revision: 0,
        evidence_set_hash: derive_peer_governance_evidence_set_hash(&body)
            .map_err(|_| StoreError::Corrupt("peer-governance set hash is invalid"))?,
        record_count: 0,
        canonical_bytes: 0,
        refresh_required: true,
    })
}

pub(crate) fn write_header(
    write: &redb::WriteTransaction,
    header: &AccountViewHeader,
) -> Result<(), StoreError> {
    header
        .validate_shape()
        .map_err(|_| StoreError::Corrupt("account-view header is invalid"))?;
    let bytes = encode_canonical_body(header)
        .map_err(|_| StoreError::Corrupt("account-view header does not encode"))?;
    note_view_bytes(bytes.len());
    write
        .open_table(schema::ACCOUNT_VIEW_HEADER)?
        .insert(header_key(header.account_id).as_slice(), bytes.as_slice())?;
    Ok(())
}

pub(crate) fn remove_header(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<(), StoreError> {
    write
        .open_table(schema::ACCOUNT_VIEW_HEADER)?
        .remove(header_key(account_id).as_slice())?;
    Ok(())
}

pub(crate) fn write_state(
    write: &redb::WriteTransaction,
    state: &AccountViewState,
) -> Result<(), StoreError> {
    state
        .validate_shape()
        .map_err(|_| StoreError::Corrupt("account-view state is invalid"))?;
    let bytes = encode_canonical_body(state)
        .map_err(|_| StoreError::Corrupt("account-view state does not encode"))?;
    note_view_bytes(bytes.len());
    write
        .open_table(schema::ACCOUNT_VIEW_STATE)?
        .insert(header_key(state.account_id).as_slice(), bytes.as_slice())?;
    Ok(())
}

pub(crate) fn read_state_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Option<AccountViewState>, StoreError> {
    decode_optional(
        write
            .open_table(schema::ACCOUNT_VIEW_STATE)?
            .get(header_key(account_id).as_slice())?
            .map(|value| value.value().to_vec()),
        "account-view state",
    )
}

/// Reads the state (or the empty state) and writes the result of `change`.
pub(crate) fn change_state_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    change: impl FnOnce(&mut AccountViewState),
) -> Result<AccountViewState, StoreError> {
    let mut state = read_state_in_write(write, account_id)?
        .unwrap_or_else(|| AccountViewState::empty(account_id));
    if state.account_id != account_id {
        return Err(StoreError::Corrupt(
            "account-view state names another account",
        ));
    }
    change(&mut state);
    write_state(write, &state)?;
    Ok(state)
}

pub(crate) fn write_peer_row(
    write: &redb::WriteTransaction,
    row: &AccountViewPeerRow,
) -> Result<(), StoreError> {
    row.validate_shape()
        .map_err(|_| StoreError::Corrupt("account-view peer row is invalid"))?;
    let bytes = encode_canonical_body(row)
        .map_err(|_| StoreError::Corrupt("account-view peer row does not encode"))?;
    note_view_bytes(bytes.len());
    write.open_table(schema::ACCOUNT_VIEW_PEERS)?.insert(
        peer_key(row.account_id, row.peer_account).as_slice(),
        bytes.as_slice(),
    )?;
    Ok(())
}

pub(crate) fn remove_peer_row(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    write
        .open_table(schema::ACCOUNT_VIEW_PEERS)?
        .remove(peer_key(account_id, peer_account).as_slice())?;
    Ok(())
}

pub(crate) fn mark_dirty(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
    revision: u64,
) -> Result<(), StoreError> {
    write.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?.insert(
        peer_key(account_id, peer_account).as_slice(),
        revision.to_be_bytes().as_slice(),
    )?;
    Ok(())
}

pub(crate) fn clear_dirty(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<(), StoreError> {
    write
        .open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?
        .remove(peer_key(account_id, peer_account).as_slice())?;
    Ok(())
}

pub(crate) fn clear_dirty_account(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<(), StoreError> {
    let keys = {
        let table = write.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?;
        let start = peer_key(account_id, AccountId::from_bytes([0; 32]));
        let end = peer_key(account_id, AccountId::from_bytes([u8::MAX; 32]));
        table
            .range(start.as_slice()..=end.as_slice())?
            .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut table = write.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?;
    for key in keys {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

/// Reads every peer row of the account as the fold's map.
pub(crate) fn peer_map(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<BTreeMap<AccountId, AccountViewPeerRow>, StoreError> {
    Ok(peer_rows(read, account_id)?.into_iter().collect())
}

/// Every peer key of the account, without decoding a value: the repair marks every peer dirty
/// before deleting the rows it cannot decode.
pub(crate) fn peer_keys_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Vec<AccountId>, StoreError> {
    let table = write.open_table(schema::ACCOUNT_VIEW_PEERS)?;
    let start = peer_key(account_id, AccountId::from_bytes([0; 32]));
    let end = peer_key(account_id, AccountId::from_bytes([u8::MAX; 32]));
    let mut peers = Vec::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = entry?;
        peers.push(decode_peer_key(key.value(), account_id)?);
    }
    Ok(peers)
}

/// Replaces the account's rows with `rows` in this transaction: every old peer row the set no
/// longer names is removed. Used by a whole-view publication and by test fixtures.
pub(crate) fn replace_peer_rows_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    rows: &BTreeMap<AccountId, AccountViewPeerRow>,
) -> Result<(), StoreError> {
    let old = {
        let table = write.open_table(schema::ACCOUNT_VIEW_PEERS)?;
        let start = peer_key(account_id, AccountId::from_bytes([0; 32]));
        let end = peer_key(account_id, AccountId::from_bytes([u8::MAX; 32]));
        table
            .range(start.as_slice()..=end.as_slice())?
            .map(|entry| {
                let (key, _) = entry?;
                decode_peer_key(key.value(), account_id)
            })
            .collect::<Result<BTreeSet<_>, StoreError>>()?
    };
    for peer in old.iter().filter(|peer| !rows.contains_key(peer)) {
        remove_peer_row(write, account_id, *peer)?;
    }
    for row in rows.values() {
        write_peer_row(write, row)?;
    }
    Ok(())
}

/// The set of peers a checkpoint or evidence names, so a whole publication writes every row.
pub(crate) fn checkpoint_peers(checkpoint: &AccountViewCheckpoint) -> BTreeSet<AccountId> {
    let mut peers = BTreeSet::new();
    for document in checkpoint.frontier.documents.as_slice() {
        if let Some(descriptor) = document.descriptor.relationship.as_ref() {
            peers.insert(descriptor.peer_account);
        }
    }
    for contact in checkpoint.snapshot.id_body.contacts.as_slice() {
        peers.insert(contact.peer_account);
    }
    for head in checkpoint.snapshot.id_body.relationship_heads.as_slice() {
        peers.insert(if head.event_account == checkpoint.account_id {
            head.peer_account
        } else {
            head.event_account
        });
    }
    for frontier in checkpoint.frontier.peer_governance.as_slice() {
        peers.insert(frontier.peer_account);
    }
    peers
}

/// Builds the header and every peer row a validated whole view stands for. `local_dep` is the
/// hash of the local governance heads and trusted manifest ids the view was built under.
pub(crate) fn row_set_from_validated(
    checkpoint: &AccountViewCheckpoint,
    validated: &hub_viewbase::ValidatedAccountViewCheckpoint,
    local_dep: [u8; 32],
) -> Result<(AccountViewHeader, BTreeMap<AccountId, AccountViewPeerRow>), StoreError> {
    let account_id = checkpoint.account_id;
    let header = AccountViewHeader {
        version: WireVersion::new(),
        account_id,
        manifest: checkpoint.snapshot.id_body.manifest.clone(),
        source_heads: checkpoint.snapshot.id_body.source_heads.clone(),
        governance_heads: checkpoint.frontier.governance_heads.clone(),
        profile: checkpoint.snapshot.id_body.profile.clone(),
        space_directory: checkpoint.snapshot.id_body.space_directory.clone(),
        documents: AccountDocumentFrontiers::new(
            checkpoint
                .frontier
                .documents
                .as_slice()
                .iter()
                .filter(|document| document.descriptor.relationship.is_none())
                .cloned()
                .collect(),
        )
        .map_err(|_| StoreError::Corrupt("account-view header documents exceed their bound"))?,
        local_dep,
    };
    header
        .validate_shape()
        .map_err(|_| StoreError::Corrupt("account-view header is invalid"))?;
    let documents = checkpoint
        .frontier
        .documents
        .as_slice()
        .iter()
        .filter_map(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .map(|descriptor| (descriptor.peer_account, document.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    let frontiers = checkpoint
        .frontier
        .peer_governance
        .as_slice()
        .iter()
        .map(|frontier| (frontier.peer_account, frontier.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut peers = BTreeMap::new();
    for peer_account in checkpoint_peers(checkpoint) {
        let contact = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer_account)
            .cloned();
        let relationship_heads = checkpoint
            .snapshot
            .id_body
            .relationship_heads
            .as_slice()
            .iter()
            .filter(|head| head.event_account == peer_account || head.peer_account == peer_account)
            .cloned()
            .collect::<Vec<_>>();
        let retirement_frontier = validated
            .retirement_frontier(peer_account)
            .map_or_else(Vec::new, |frontier| frontier.to_vec());
        let row = AccountViewPeerRow {
            version: WireVersion::new(),
            account_id,
            peer_account,
            contact,
            relationship_heads: TrustedRelationshipLaneHeads::new(relationship_heads).map_err(
                |_| StoreError::Corrupt("account-view peer row heads exceed their bound"),
            )?,
            document: documents.get(&peer_account).cloned(),
            peer_governance: frontiers.get(&peer_account).cloned(),
            retirement_frontier: AccountViewRetirementFrontier::new(retirement_frontier).map_err(
                |_| StoreError::Corrupt("account-view retirement frontier exceeds its bound"),
            )?,
            retirement_incarnations: AccountViewRetirementFrontier::new(
                validated
                    .retirement_incarnations(peer_account)
                    .map_or_else(Vec::new, <[_]>::to_vec),
            )
            .map_err(|_| {
                StoreError::Corrupt("account-view retirement incarnations exceed their bound")
            })?,
            pending_inbound: validated.has_pending_inbound(peer_account),
            policy_digest: validated
                .policy_digest(peer_account)
                .unwrap_or_else(hub_core::account_view::empty_peer_policy_digest),
            row_hash: [0; 32],
        };
        let row = AccountViewPeerRow {
            row_hash: row.derive_row_hash(),
            ..row
        };
        row.validate_shape()
            .map_err(|_| StoreError::Corrupt("account-view peer row is invalid"))?;
        peers.insert(peer_account, row);
    }
    Ok((header, peers))
}

/// The local dependency a header records: the local governance heads and the trusted manifest
/// ids. A peer row is built against it; when it moves every row is rebuilt.
pub(crate) fn local_dep(
    governance_heads: &[hub_core::ids::GovernanceOpId],
    manifests: &[hub_core::manifest::DeviceManifest],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-local-dep.v1");
    hasher.update(&(governance_heads.len() as u64).to_be_bytes());
    for head in governance_heads {
        hasher.update(head.as_bytes());
    }
    let mut manifest_ids = manifests
        .iter()
        .map(|manifest| manifest.manifest_id)
        .collect::<Vec<_>>();
    manifest_ids.sort_unstable();
    manifest_ids.dedup();
    hasher.update(&(manifest_ids.len() as u64).to_be_bytes());
    for manifest_id in manifest_ids {
        hasher.update(manifest_id.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// Builds rows from a checkpoint alone, for fixtures that install a view without a full
/// reduction: retirement and policy identities are empty, which a refresh replaces.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn row_set_from_checkpoint(
    checkpoint: &AccountViewCheckpoint,
) -> Result<(AccountViewHeader, BTreeMap<AccountId, AccountViewPeerRow>), StoreError> {
    let account_id = checkpoint.account_id;
    let header = AccountViewHeader {
        version: WireVersion::new(),
        account_id,
        manifest: checkpoint.snapshot.id_body.manifest.clone(),
        source_heads: checkpoint.snapshot.id_body.source_heads.clone(),
        governance_heads: checkpoint.frontier.governance_heads.clone(),
        profile: checkpoint.snapshot.id_body.profile.clone(),
        space_directory: checkpoint.snapshot.id_body.space_directory.clone(),
        documents: AccountDocumentFrontiers::new(
            checkpoint
                .frontier
                .documents
                .as_slice()
                .iter()
                .filter(|document| document.descriptor.relationship.is_none())
                .cloned()
                .collect(),
        )
        .map_err(|_| StoreError::Corrupt("account-view header documents exceed their bound"))?,
        local_dep: [0; 32],
    };
    let documents = checkpoint
        .frontier
        .documents
        .as_slice()
        .iter()
        .filter_map(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .map(|descriptor| (descriptor.peer_account, document.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    let frontiers = checkpoint
        .frontier
        .peer_governance
        .as_slice()
        .iter()
        .map(|frontier| (frontier.peer_account, frontier.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut peers = BTreeMap::new();
    for peer_account in checkpoint_peers(checkpoint) {
        let contact = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer_account)
            .cloned();
        let relationship_heads = checkpoint
            .snapshot
            .id_body
            .relationship_heads
            .as_slice()
            .iter()
            .filter(|head| head.event_account == peer_account || head.peer_account == peer_account)
            .cloned()
            .collect::<Vec<_>>();
        let row = AccountViewPeerRow {
            version: WireVersion::new(),
            account_id,
            peer_account,
            contact,
            relationship_heads: TrustedRelationshipLaneHeads::new(relationship_heads).map_err(
                |_| StoreError::Corrupt("account-view peer row heads exceed their bound"),
            )?,
            document: documents.get(&peer_account).cloned(),
            peer_governance: frontiers.get(&peer_account).cloned(),
            retirement_frontier: AccountViewRetirementFrontier::new(Vec::new())
                .map_err(|_| StoreError::Corrupt("account-view retirement frontier is invalid"))?,
            retirement_incarnations: AccountViewRetirementFrontier::new(Vec::new())
                .map_err(|_| StoreError::Corrupt("account-view retirement frontier is invalid"))?,
            pending_inbound: false,
            policy_digest: hub_core::account_view::empty_peer_policy_digest(),
            row_hash: [0; 32],
        };
        let row = AccountViewPeerRow {
            row_hash: row.derive_row_hash(),
            ..row
        };
        peers.insert(peer_account, row);
    }
    Ok((header, peers))
}

/// Whether a peer row is a contact the profile cache may keep.
pub(crate) fn row_is_accepted(row: &AccountViewPeerRow) -> bool {
    row.contact
        .as_ref()
        .is_some_and(|contact| contact.state == ContactState::ACCEPTED)
}

fn decode_optional<T: serde::de::DeserializeOwned + hub_core::codec::CanonicalBody>(
    bytes: Option<Vec<u8>>,
    what: &'static str,
) -> Result<Option<T>, StoreError> {
    bytes
        .map(|bytes| decode_canonical_body::<T>(&bytes).map_err(|_| StoreError::Corrupt(what)))
        .transpose()
}

/// The state a publication writes: the previous revisions plus one view revision.
pub(crate) fn state_for_publication(
    previous: Option<&AccountViewState>,
    header: &AccountViewHeader,
    peers: &BTreeMap<AccountId, AccountViewPeerRow>,
) -> AccountViewState {
    let previous = previous
        .cloned()
        .unwrap_or_else(|| AccountViewState::empty(header.account_id));
    state_for_rows(
        header.account_id,
        previous.view_revision.saturating_add(1),
        previous.account_touch,
        previous.dirty_sequence,
        header,
        peers,
    )
}

/// Writes one whole row set in the caller's transaction: the rows, the header, the state and no
/// dirty mark. The caller writes the block index and intervals beside it.
pub(crate) fn apply_row_set_in_write(
    write: &redb::WriteTransaction,
    header: &AccountViewHeader,
    peers: &BTreeMap<AccountId, AccountViewPeerRow>,
    state: &AccountViewState,
) -> Result<(), StoreError> {
    replace_peer_rows_in_write(write, header.account_id, peers)?;
    write_header(write, header)?;
    write_state(write, state)?;
    clear_dirty_account(write, header.account_id)?;
    let accepted = peers
        .values()
        .filter(|row| row_is_accepted(row))
        .map(|row| row.peer_account)
        .collect::<BTreeSet<_>>();
    crate::profile_cache::reclaim_in_write(write, header.account_id, &accepted)?;
    // Review H2: a friend blocked or removed loses its waiting mini app updates here.
    crate::webxdc_state::reclaim_pending_in_write(
        write,
        header.account_id,
        &accepted,
        hub_core::time::unix_now_ms_saturating(),
    )?;
    Ok(())
}

/// A row's encoded length, for the publication byte counter.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn encoded_len<T: hub_core::codec::CanonicalBody>(value: &T) -> usize {
    encode_canonical_body(value).map_or(0, |bytes| bytes.len())
}

/// Reads the state a fresh store has: the empty one.
pub(crate) fn state_or_empty(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<AccountViewState, StoreError> {
    Ok(read_state(read, account_id)?.unwrap_or_else(|| AccountViewState::empty(account_id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_sums_add_and_subtract() {
        let one = {
            let mut value = [0_u8; 32];
            value[31] = 1;
            value
        };
        let all = [u8::MAX; 32];
        assert_eq!(
            hub_core::account_view::wrapping_sub_256(
                hub_core::account_view::wrapping_add_256(all, one),
                one
            ),
            all
        );
        assert_eq!(
            hub_core::account_view::wrapping_add_256(all, one),
            [0_u8; 32]
        );
    }

    #[test]
    fn a_peer_key_names_two_accounts() {
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        assert_eq!(
            decode_peer_key(&peer_key(account, peer), account).unwrap(),
            peer
        );
        assert!(decode_peer_key(&peer_key(peer, account), account).is_err());
    }
}

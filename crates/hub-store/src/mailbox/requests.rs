//! First-contact controls stage durably before latest-authority work and acquire no early ACK.

use super::{MailboxError, MailboxRepository, MailboxResult, quarantine, schema};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        copy::Copy,
        ids::{CopyId, GrantId, StoreId},
        storage_types::client_ticket::{ClientControlJob, ClientControlKind, ClientControlState},
    },
};
use redb::{ReadableDatabase, ReadableTable};
mod admission;
mod admission_inputs;
mod cleanup;
pub use cleanup::{RequestCleanupCursor, RequestCleanupPage};
mod complete;
mod discovery;
pub use admission::{IncomingRequestCommit, MAX_PENDING_INBOUND_REQUESTS, PreparedIncomingRequest};
mod lifecycle;
mod live;
pub use live::{LiveRequestPage, LiveRequestStage, PreparedLiveControl, PreparedLiveRequest};
mod outbox;

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::RefCell;

    type Hook = Box<dyn FnOnce(&crate::Store)>;

    thread_local! {
        static BEFORE_WRITE: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Runs `hook` once between the request-outbox candidate read and its closing write.
    pub(crate) fn set_before_write(hook: Hook) {
        BEFORE_WRITE.with(|armed| *armed.borrow_mut() = Some(hook));
    }

    pub(super) fn run(store: &crate::Store) {
        if let Some(hook) = BEFORE_WRITE.with(|armed| armed.borrow_mut().take()) {
            hook(store);
        }
    }
}
pub(in crate::mailbox) mod semantic;
mod stage;
pub use complete::PreparedControlJob;
pub use outbox::{PreparedRequestIntent, RequestOutboxCursor, RequestOutboxPage};
pub use semantic::ControlEventPage;

mod claim;
pub use claim::{ControlClaimIssue, ControlClaimPage};
#[cfg(test)]
mod outbox_tests;
#[cfg(test)]
mod tests;

pub(crate) fn contains_control_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
) -> MailboxResult<bool> {
    Ok(tx
        .open_table(schema::MAILBOX_CONTROL_JOBS)?
        .get(control_key(account, store, id).as_slice())?
        .is_some())
}
pub(crate) fn held_control_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    identity: [u8; 32],
) -> MailboxResult<bool> {
    let row = tx
        .open_table(schema::MAILBOX_CONTROL_JOBS)?
        .get(control_key(account, store, id).as_slice())?
        .map(|v| decode_canonical_body::<ClientControlJob>(v.value()))
        .transpose()?;
    held(row, account, store, id, identity)
}
pub(crate) fn held_control_in_read(
    tx: &redb::ReadTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    identity: [u8; 32],
) -> MailboxResult<bool> {
    let row = tx
        .open_table(schema::MAILBOX_CONTROL_JOBS)?
        .get(control_key(account, store, id).as_slice())?
        .map(|v| decode_canonical_body::<ClientControlJob>(v.value()))
        .transpose()?;
    held(row, account, store, id, identity)
}
fn held(
    row: Option<ClientControlJob>,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    identity: [u8; 32],
) -> MailboxResult<bool> {
    let Some(row) = row else {
        return Ok(false);
    };
    if row.account != account || row.store != store || row.copy_id != id {
        return Err(MailboxError::Integrity("held control identity"));
    }
    Ok(row.state == ClientControlState::VERIFIED
        && row.identity == identity
        && row.authority_fingerprint != [0; 32])
}
pub(super) fn control_key(account: AccountId, store: StoreId, id: CopyId) -> Vec<u8> {
    [
        account.as_bytes().as_slice(),
        store.as_bytes(),
        id.as_bytes(),
    ]
    .concat()
}
pub(in crate::mailbox) fn control_identity(kind: ClientControlKind, body: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("hub.mailbox.local-control-identity.v1");
    hash.update(&kind.code().to_be_bytes());
    hash.update(body);
    *hash.finalize().as_bytes()
}

mod anchor;
pub use anchor::{RequestAnchorResolution, forget_process_state as forget_anchor_cache};

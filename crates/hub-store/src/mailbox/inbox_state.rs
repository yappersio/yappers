//! Atomic receive acceptance reuses the house inbox/history reducer and adds ACK work.

#[cfg(test)]
mod metadata_tests;
#[cfg(test)]
mod receive_tests;

mod ack_scan;
mod acknowledgements;
pub use ack_scan::{AckConfirmation, AckPage, ReceiveScanIssue};
mod commit;
pub(crate) mod live;
pub use live::PreparedLiveHeld;
pub(crate) mod local;
mod maintenance;
mod placeholders;
mod planning;
mod rejection;
pub(crate) mod skips;
pub use placeholders::MailboxPlaceholder;
pub(crate) use rejection::reject_copy_in_write;
pub use skips::DeferredScope;
mod prepare;
pub(crate) mod storage;
mod types;

pub(crate) use acknowledgements::persist_ack;
pub(crate) use commit::{persist_held, persist_received_held};
pub use maintenance::{ReceiveCleanupCursor, ReceiveCleanupPage};
pub use planning::ReceivePlan;
pub use types::{CopyIdentityKey, PreparedReceive, ReceiveCommit, ReceiveContent, ReceiveInput};

use hub_core::{
    ids::{AccountId, DeliveryId},
    mailbox::{
        copy::InnerKind,
        ids::{CopyId, StoreId},
    },
};

pub(super) fn identity(
    account: AccountId,
    peer: AccountId,
    logical: DeliveryId,
    revision: u32,
    kind: InnerKind,
) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("hub.mailbox.local-receive-identity.v1");
    hash.update(account.as_bytes());
    hash.update(peer.as_bytes());
    hash.update(logical.as_bytes());
    hash.update(&revision.to_be_bytes());
    hash.update(&kind.code().to_be_bytes());
    *hash.finalize().as_bytes()
}
pub(super) fn held_key(account: AccountId, identity: &[u8; 32]) -> Vec<u8> {
    [account.as_bytes().as_slice(), identity].concat()
}
pub(super) fn ack_key(account: AccountId, store: StoreId, id: CopyId) -> Vec<u8> {
    [
        account.as_bytes().as_slice(),
        store.as_bytes(),
        id.as_bytes(),
    ]
    .concat()
}

pub(crate) fn derive_ack_rows(
    input: &ReceiveInput<'_>,
    logical: DeliveryId,
    revision: u32,
) -> super::MailboxResult<Vec<hub_core::mailbox::storage_types::client_receive::ClientAckRow>> {
    use hub_core::mailbox::{
        inbox::AckDisposition,
        storage_types::client_receive::{ClientAckRow, ReceiveAckState},
    };
    if !(1..=2).contains(&input.copy_keys.len())
        || input.header.not_after != input.inner.not_after()
    {
        return Err(super::MailboxError::InvalidInput("receive copy bindings"));
    }
    let identity = identity(
        input.account,
        input.peer,
        logical,
        revision,
        input.inner.kind(),
    );
    let mut seen = std::collections::BTreeSet::new();
    let mut source = false;
    let mut rows = Vec::new();
    for key in input.copy_keys {
        if !seen.insert(key.store()) {
            return Err(super::MailboxError::InvalidInput("duplicate receive store"));
        }
        let id = key.derived_copy_id(logical, revision, input.inner.kind())?;
        if key.store() == input.store {
            if id != input.header.copy_id || key.grant() != input.header.grant_id {
                return Err(super::MailboxError::ImmutableConflict);
            }
            source = true;
        }
        rows.push(ClientAckRow {
            account: input.account,
            store: key.store(),
            copy_id: id,
            identity,
            not_after: input.inner.not_after(),
            disposition: AckDisposition::STORED,
            state: ReceiveAckState::PENDING,
            catchup_pending: false,
            ext: Default::default(),
        });
    }
    if !source {
        return Err(super::MailboxError::InvalidInput("source key missing"));
    }
    Ok(rows)
}

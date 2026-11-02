//! Pending consent retains ordinary copies un-ACKed until the signed decision.
//! Uses only the existing contact projection; tickets never imply acceptance.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use hub_core::{
    codec::CanonicalBytes,
    ids::AccountId,
    mailbox::{copy::Copy, ids::StoreId},
    wire::ContactState,
};
use hub_store::mailbox::{MailboxError, MailboxResult};

/// Whether pending or unavailable projection prevents a terminal transport refusal.
pub(super) fn must_wait(
    store: &hub_store::Store,
    account: AccountId,
    source: StoreId,
    copy: &CanonicalBytes<Copy, 278762>,
) -> MailboxResult<bool> {
    let header = copy.decode()?.header.decode()?;
    let peers =
        store
            .mailbox()
            .receive_key_candidates(account, source, header.grant_id, header.epoch)?;
    let checkpoint = match store.account_views().load_current_checkpoint(account) {
        Ok(Some(checkpoint)) => checkpoint,
        // A missing/stale view establishes no terminal refusal. Keep the original
        // deadline and retry after the relationship publication, without an ACK.
        Ok(None) => return Ok(true),
        Err(hub_store::AccountViewCheckpointStoreError::Store(error)) => return Err(error.into()),
        Err(_) => return Err(MailboxError::PendingAuthority),
    };
    Ok(peers.is_empty()
        || peers.iter().any(|peer| {
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| {
                    contact.peer_account == peer.peer()
                        && (contact.state == ContactState::PENDING
                            || contact.state == ContactState::ACCEPTED)
                })
        }))
}

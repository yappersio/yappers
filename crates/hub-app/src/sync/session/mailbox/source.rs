//! A peer's coherent private state survives publication churn; only clean session completion advances it.
use super::*;
use hub_core::mailbox::storage_types::client_sync::ClientSyncSource;

pub(super) fn prepare(
    core: &OwnedDocumentSyncSession,
    page_bytes: u32,
) -> Result<(Option<MailboxSyncState>, Option<Snapshot>), DocumentSyncSessionError> {
    let account = core.context.account_id();
    let peer = core.context.peer_device_id();
    let repository = core.app.store.mailbox();
    let result = (|| {
        let existing = repository.sync_source(account, peer)?;
        let captured = if let Some(row) = existing {
            if row.page_bytes == page_bytes {
                Some(row)
            } else {
                Some(repository.capture_sync_source(
                    account,
                    peer,
                    row.state.decode()?,
                    page_bytes,
                    &mut hub_crypto::OsEntropy,
                )?)
            }
        } else {
            repository
                .current_sync_state(account)?
                .map(|state| {
                    repository.capture_sync_source(
                        account,
                        peer,
                        state,
                        page_bytes,
                        &mut hub_crypto::OsEntropy,
                    )
                })
                .transpose()?
        };
        let Some(row) = captured else {
            return Ok((None, None));
        };
        let state = row.state.decode()?;
        let outgoing = snapshot(row, state.publisher_revision)?;
        Ok::<_, MailboxError>((Some(state), Some(outgoing)))
    })();
    match result {
        Ok(value) => Ok(value),
        Err(
            MailboxError::PendingAuthority
            | MailboxError::Unsupported(_)
            | MailboxError::Capacity(_),
        )
        | Err(MailboxError::Canonical(CanonicalWireError::Unknown(_))) => Ok((None, None)),
        Err(error) => Err(error.into()),
    }
}
fn snapshot(row: ClientSyncSource, revision: u64) -> Result<Snapshot, MailboxError> {
    let bytes = row.state.as_bytes().to_vec();
    if blake3::hash(&bytes).as_bytes() != &row.digest {
        return Err(MailboxError::Integrity("frozen sync digest"));
    }
    let count = bytes.len().div_ceil(row.page_bytes as usize) as u32;
    Ok(Snapshot {
        bytes,
        digest: row.digest,
        state_id: row.state_id,
        start: row.next_page,
        revision,
        page_bytes: row.page_bytes,
        count,
        emitted: 0,
    })
}
impl DocumentSyncSession {
    pub(in crate::sync) async fn finish_mailbox_on_cpu(
        &mut self,
    ) -> Result<(), DocumentSyncSessionError> {
        self.run_on_cpu(|core| {
            if let Some(snapshot) = core
                .mailbox
                .as_ref()
                .and_then(|exchange| exchange.outgoing.as_ref())
            {
                core.app.store.mailbox().finish_sync_source(
                    core.context.account_id(),
                    core.context.peer_device_id(),
                    snapshot.state_id,
                    snapshot.start,
                    snapshot.emitted,
                )?;
            }
            Ok(())
        })
        .await
    }
}

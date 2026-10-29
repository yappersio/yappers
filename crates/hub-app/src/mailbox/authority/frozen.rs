//! A locally frozen authority candidate retains the exact signed prefix and
//! canonical governance page boundaries for another store after an interruption.
//! It confers no latest peer membership or installation permission.
use super::*;
use hub_core::mailbox::record_stream::GovernancePageBytes;
use hub_store::mailbox::restore::DurablePublication;

/// Complete verified local snapshot, without a latest-acquisition capability.
pub(crate) struct FrozenAuthoritySnapshot {
    start: AccountAuthorityStart,
    governance: Vec<GovernancePageBytes>,
    authority: ValidatedMailboxAuthority,
}
impl FrozenAuthoritySnapshot {
    /// Exact device-signed prefix, including retained extension fields.
    pub(crate) fn start(&self) -> &AccountAuthorityStart {
        &self.start
    }
    /// Exact original page boundaries and canonical child bytes.
    pub(crate) fn governance(&self) -> &[GovernancePageBytes] {
        &self.governance
    }
    /// Complete root-verified source manifest/operations, without latest membership permission.
    pub(crate) fn authority(&self) -> &ValidatedMailboxAuthority {
        &self.authority
    }
}

/// Reads only a reopened disk-ready authority publication under current ownership.
/// One decrypted transport page is buffered at a time; exact governance page
/// bytes are retained within the existing 64 MiB closure ceiling for replication.
pub(crate) fn read(
    store: &hub_store::Store,
    publication: &DurablePublication,
    seal_key: &[u8; 32],
) -> Result<FrozenAuthoritySnapshot, AuthorityError> {
    let current = store
        .mailbox()
        .durable_publication(publication.account(), publication.job())?
        .ok_or(AuthorityError::Binding)?;
    if current.store() != publication.store() || current.head() != publication.head() {
        return Err(AuthorityError::Binding);
    }
    let head = current.head().decode()?;
    if head.kind != RecordKind::ACCOUNT_AUTHORITY || head.total_bytes > 65 * 1024 * 1024 {
        return Err(AuthorityError::Binding);
    }
    let service = current.store();
    let mut reader = reader::RecordReader::new(
        head.clone(),
        |index| {
            Ok(store
                .mailbox()
                .staged_record_page(current.account(), current.job(), index)?)
        },
        |index, page| {
            Ok(open_authority_page(
                seal_key,
                &RecordPageContext {
                    store: service,
                    record_id: &head.record_id,
                    index,
                    count: head.page_count,
                    plaintext_hash: &head.plaintext_hash,
                },
                page,
            )?)
        },
    );
    let mut governance = Vec::new();
    let result = read_authority_stream(&mut reader, |page| {
        governance.push(page.clone());
        Ok::<_, CanonicalWireError>(())
    })
    .map_err(AuthorityError::from);
    let start = reader.finish(result)?;
    if start.revision != head.revision {
        return Err(AuthorityError::Binding);
    }
    let mut operations = Vec::new();
    for page in &governance {
        for operation in page.decode()?.operations.as_slice() {
            operations.push(operation.decode()?);
        }
    }
    let (start, authority) = validate_snapshot(current.account(), start, operations)?;
    // This also fences an intervening database replacement or ownership change.
    let _ = store.mailbox().publication_page(&current, 0)?;
    Ok(FrozenAuthoritySnapshot {
        start,
        governance,
        authority,
    })
}

#[cfg(test)]
mod tests;

//! Ciphertext integrity, page readability and local failures are classified before content rejection.
use super::*;
use hub_core::{ids::AccountId, mailbox::ids::StoreId};
use hub_crypto::mailbox::{RecordPageContext, open_authority_page};

#[expect(
    clippy::too_many_arguments,
    reason = "Binds one downloaded record to its exact key and root-removal/head verification evidence."
)]
pub(super) fn completed(
    store: &Store,
    account: AccountId,
    service: StoreId,
    job: [u8; 16],
    head: &RecordHead,
    seal_key: [u8; 32],
    head_verified: bool,
    removed_publisher: bool,
) -> Result<Option<Remote>, AuthorityPublishError> {
    if removed_publisher && store.mailbox().record_progress(account, job)?.is_some_and(|progress| {
        progress.row().state == hub_core::mailbox::storage_types::client_restore::RecordDownloadState::UNSUPPORTED
            && progress.row().format_level >= hub_core::FORMAT_LEVEL
    }) {
        store.mailbox().discard_record_turn(account, job)?;
        return Ok(Some(Remote { head: CanonicalBytes::from_value(head)?, snapshot: None, pages: Vec::new(),
            seal_key, head_verified, removed_publisher }));
    }
    if let Err(error) = store.mailbox().complete_record_download(account, job) {
        let _ = store.mailbox().discard_record_turn(account, job);
        return Err(error.into());
    }
    let mut hash = blake3::Hasher::new();
    let mut later_page_failed = false;
    for index in 0..head.page_count {
        let page = store.mailbox().staged_record_page(account, job, index)?;
        match open_authority_page(
            &seal_key,
            &RecordPageContext {
                store: service,
                record_id: &head.record_id,
                index,
                count: head.page_count,
                plaintext_hash: &head.plaintext_hash,
            },
            &page,
        ) {
            Ok(plaintext) => {
                hash.update(&plaintext);
            }
            Err(_) if index > 0 => {
                later_page_failed = true;
                break;
            }
            Err(_) => return Err(AuthorityPublishError::Unreadable),
        }
    }
    if !later_page_failed && hash.finalize().as_bytes() != &head.plaintext_hash {
        let _ = store.mailbox().discard_record_turn(account, job);
        return Err(FetchError::Identity.into());
    }
    let snapshot = if later_page_failed {
        None
    } else {
        match frozen::open_source(account, service, head, &seal_key, |index| {
            Ok(store.mailbox().staged_record_page(account, job, index)?)
        }) {
            Ok(snapshot) => Some(Arc::new(snapshot)),
            Err(error) if error.is_unknown() && !removed_publisher => {
                store.mailbox().retain_record_unknown(account, job)?;
                return Err(AuthorityPublishError::Pending);
            }
            Err(error @ AuthorityError::Repository(_)) => return Err(error.into()),
            Err(_) => None,
        }
    };
    if snapshot.is_none() && !head_verified && !removed_publisher {
        let _ = store.mailbox().discard_record_turn(account, job);
        return Err(FetchError::Identity.into());
    }
    let pages = if snapshot.is_some() {
        (0..head.page_count)
            .map(|index| store.mailbox().staged_record_page(account, job, index))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    Ok(Some(Remote {
        head: CanonicalBytes::from_value(head)?,
        snapshot,
        seal_key,
        pages,
        head_verified,
        removed_publisher,
    }))
}

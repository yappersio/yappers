//! Owner selectors are CAS evidence; only a complete validated stream can support containment.
use super::*;
use crate::mailbox::{authority::frozen, connections::SlotConnection};
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        error::ErrorCode,
        records::{RecordHead, RecordKind},
        replies::RecordGetReply,
        storage_types::client_acquisition::RECORD_REPLY_WIRE_BYTES,
    },
};
use hub_net::protocols::mailbox::ClientError;
use hub_store::mailbox::acquisition::AcquisitionMode;

pub(super) struct Remote {
    pub head: CanonicalBytes<RecordHead, 296>,
    pub snapshot: Option<Arc<frozen::FrozenAuthoritySnapshot>>,
    pub pages: Vec<Vec<u8>>,
    pub seal_key: [u8; 32],
}

pub(super) fn not_found(error: &FetchError) -> bool {
    matches!(
        error,
        FetchError::Client(ClientError::Refused {
            code: ErrorCode::NOT_FOUND,
            ..
        })
    )
}

/// Charges even cancelled reads to the existing own-account acquisition allowance.
pub(super) async fn get(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &SlotConnection,
    record: Option<[u8; 32]>,
    index: u32,
    now: u64,
) -> Result<Option<RecordGetReply>, AuthorityPublishError> {
    let account = opportunity.account();
    let db = Arc::clone(store);
    let reserved = blocking(resources, opportunity, move || {
        Ok(db.mailbox().reserve_acquisition_bytes(
            account,
            account,
            AcquisitionMode::Automatic,
            now,
            RECORD_REPLY_WIRE_BYTES as u64,
        )?)
    })
    .await?;
    let reply = match connection
        .owned_record(opportunity, RecordKind::ACCOUNT_AUTHORITY, record, index)
        .await
    {
        Ok(reply) => reply,
        Err(error) if not_found(&error) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if reply.page_index != index
        || record.is_some_and(|id| reply.head.decode().is_ok_and(|head| head.record_id != id))
    {
        return Err(FetchError::Identity.into());
    }
    let actual = encode_canonical_body(&reply)?.len()
        + hub_core::mailbox::ops::MailboxFrame::MAX_WIRE_OVERHEAD_BYTES;
    let db = Arc::clone(store);
    blocking(resources, opportunity, move || {
        db.mailbox()
            .settle_acquisition_bytes(reserved, actual as u64)?;
        Ok(())
    })
    .await?;
    Ok(Some(reply))
}

pub(super) async fn current(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &SlotConnection,
    target: &materialize::Target,
    now: u64,
) -> Result<Option<Remote>, AuthorityPublishError> {
    let Some(first) = get(store, resources, opportunity, connection, None, 0, now).await? else {
        return Ok(None);
    };
    let account = opportunity.account();
    let head = first.head.decode()?;
    if head.kind != hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY
        || head.total_bytes > 65 * 1024 * 1024
        || head.page_count > 1024
    {
        return Err(FetchError::Identity.into());
    }
    let (db, anchor, exact, first_page) = (
        Arc::clone(store),
        target.job,
        first.head.clone(),
        first.page.clone(),
    );
    let cached = blocking(resources, opportunity, move || {
        let publication =
            db.mailbox()
                .publication_for_record(account, anchor, exact.decode()?.record_id)?;
        let Some(publication) = publication.filter(|publication| publication.head() == &exact)
        else {
            return Ok(None);
        };
        let snapshot = frozen::read(&db, &publication)?;
        let (_, pages) = db
            .mailbox()
            .staged_record_pages(account, publication.job())?;
        if pages
            .first()
            .is_none_or(|page| page.as_slice() != first_page.as_slice())
        {
            return Err(FetchError::Identity.into());
        }
        Ok(Some(Remote {
            head: exact,
            snapshot: Some(Arc::new(snapshot)),
            seal_key: publication.seal_key().ok_or(AuthorityError::Binding)?,
            pages,
        }))
    })
    .await?;
    if cached.is_some() {
        return Ok(cached);
    }
    let (db, service, exact) = (Arc::clone(store), target.service, first.head.clone());
    let job = download_job(account, service, &head.record_id);
    let (mut next, head_verified) = blocking(resources, opportunity, move || {
        let roster = db
            .mailbox()
            .store_control(account, service)?
            .ok_or(MailboxError::PendingAuthority)?
            .roster
            .decode()?;
        let mut verified = false;
        for slot in roster.slots.as_slice() {
            let slot = slot.decode()?;
            if slot.slot == exact.decode()?.publisher_slot {
                verified = hub_crypto::mailbox::verify_record_head(
                    hub_core::wire::Ed25519PublicKey::from_bytes(slot.slot_key),
                    service,
                    roster.allocation,
                    &exact.decode()?,
                )
                .is_ok();
                break;
            }
        }
        db.mailbox().admit_authority_snapshot(
            account,
            account,
            exact.decode()?.plaintext_hash,
            now,
            AcquisitionMode::Automatic,
        )?;
        let progress = db
            .mailbox()
            .begin_record_download(account, account, service, job, exact, true, now)?;
        if progress.row().state
            == hub_core::mailbox::storage_types::client_restore::RecordDownloadState::UNSUPPORTED
            && progress.row().format_level >= hub_core::FORMAT_LEVEL
        {
            return Err(AuthorityPublishError::Pending);
        }
        let progress =
            db.mailbox()
                .stage_record_page(account, job, 0, first.page.as_slice(), now)?;
        Ok((progress.row().next_page, verified))
    })
    .await?;
    // Four pages including page zero; partial staging resumes on a later bounded turn.
    for _ in 1..4 {
        if next >= head.page_count {
            break;
        }
        let reply = get(
            store,
            resources,
            opportunity,
            connection,
            Some(head.record_id),
            next,
            now,
        )
        .await?
        .ok_or(AuthorityPublishError::Pending)?;
        if reply.head != CanonicalBytes::from_value(&head)? {
            return Err(FetchError::Identity.into());
        }
        let db = Arc::clone(store);
        next = blocking(resources, opportunity, move || {
            Ok(db
                .mailbox()
                .stage_record_page(account, job, next, reply.page.as_slice(), now)?
                .row()
                .next_page)
        })
        .await?;
    }
    if next != head.page_count {
        return Err(AuthorityPublishError::Pending);
    }
    let (db, seal_key) = (Arc::clone(store), target.seal_key);
    let previous_key = target
        .existing
        .as_ref()
        .and_then(DurablePublication::seal_key)
        .filter(|previous| previous != &seal_key);
    blocking(resources, opportunity, move || {
        // Completion authenticates every ciphertext byte before invalid content may be superseded.
        db.mailbox().complete_record_download(account, job)?;
        let mut selected_key = seal_key;
        let mut result = frozen::open_source(account, service, &head, &selected_key, |index| {
            Ok(db.mailbox().staged_record_page(account, job, index)?)
        });
        if result.as_ref().is_err_and(|error| !error.is_unknown())
            && let Some(previous) = previous_key
        {
            selected_key = previous;
            result = frozen::open_source(account, service, &head, &selected_key, |index| {
                Ok(db.mailbox().staged_record_page(account, job, index)?)
            });
        }
        let snapshot = match result {
            Ok(snapshot) => Some(Arc::new(snapshot)),
            Err(error) if error.is_unknown() => {
                db.mailbox().retain_record_unknown(account, job)?;
                return Err(AuthorityPublishError::Pending);
            }
            Err(_) if head_verified => None,
            Err(_) => return Err(FetchError::Identity.into()),
        };
        let pages = (0..head.page_count)
            .map(|index| db.mailbox().staged_record_page(account, job, index))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(Remote {
            head: CanonicalBytes::from_value(&head)?,
            snapshot,
            seal_key: selected_key,
            pages,
        }))
    })
    .await
}
fn download_job(
    account: hub_core::ids::AccountId,
    service: hub_core::mailbox::ids::StoreId,
    record: &[u8; 32],
) -> [u8; 16] {
    let mut digest = blake3::Hasher::new_derive_key("hub.mailbox.owner-authority-download.v1");
    digest.update(account.as_bytes());
    digest.update(service.as_bytes());
    digest.update(record);
    let mut job = [0; 16];
    for (out, byte) in job.iter_mut().zip(digest.finalize().as_bytes()) {
        *out = *byte;
    }
    job
}

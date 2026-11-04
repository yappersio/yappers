//! Exact bounded responses retain their receive guards through durable accounting and Unknown staging.
use super::*;
use hub_core::mailbox::{records::RecordKind, replies::RecordGetReply};
use hub_crypto::EntropySource;

/// One pinned/latest page selection and its corrected accounting time.
#[derive(Clone, Copy)]
pub(super) struct PageSelection {
    /// Requested record family.
    pub(super) kind: RecordKind,
    /// Exact candidate, or None for the current head.
    pub(super) record: Option<[u8; 32]>,
    /// Requested zero-based encrypted page index.
    pub(super) index: u32,
    /// Current corrected reservation time, in milliseconds.
    pub(super) now: u64,
    /// Original turn request allowance, including understood refusals.
    pub(super) limit: usize,
}

pub(super) async fn fetch_page<S: RecordSource>(
    store: Arc<hub_store::Store>,
    lease: Lease,
    request: &AcquisitionRequest,
    source: &S,
    selection: PageSelection,
    entropy: &mut impl EntropySource,
    attempted: &mut usize,
) -> Result<RecordGetReply, AcquisitionError> {
    let mut retried = false;
    loop {
        let result = fetch_page_once(
            Arc::clone(&store),
            lease.clone(),
            request,
            source,
            selection,
            entropy,
            attempted,
        )
        .await;
        if let Err(AcquisitionError::Transport(hub_net::protocols::mailbox::ClientError::Refused {
            code,
            retry_after_ms,
            ..
        })) = &result
            && *code == hub_core::mailbox::error::ErrorCode::RETRY_LATER
            && !retried
            && *attempted < selection.limit
        {
            let after = std::time::Duration::from_millis(u64::from(*retry_after_ms).max(1));
            if after
                >= lease
                    .deadline
                    .saturating_duration_since(tokio::time::Instant::now())
            {
                return Err(hub_net::protocols::mailbox::ClientError::Timeout.into());
            }
            // Leave the common request allowance available to the alternate source.
            retried = true;
            tokio::time::sleep(after).await;
            continue;
        }
        return result;
    }
}

async fn fetch_page_once<S: RecordSource>(
    store: Arc<hub_store::Store>,
    lease: Lease,
    request: &AcquisitionRequest,
    source: &S,
    selection: PageSelection,
    entropy: &mut impl EntropySource,
    attempted: &mut usize,
) -> Result<RecordGetReply, AcquisitionError> {
    let PageSelection {
        kind,
        record,
        index,
        now,
        ..
    } = selection;
    let mut id = [0; 16];
    entropy.fill(&mut id)?;
    if id == [0; 16] {
        return Err(AcquisitionError::Binding);
    }
    let (account, peer, mode) = (request.account, request.peer, request.mode);
    let query = hub_store::mailbox::acquisition::AcquisitionQuery {
        account,
        peer,
        mode,
        store: source.store(),
        kind,
        record_id: record,
        page_index: index,
    };
    let maximum = hub_net::protocols::mailbox::MailboxSession::RECORD_GET_REPLY_WIRE_BYTES;
    let reserved = blocking(Arc::clone(&store), lease.clone(), move |store| {
        if store.mailbox().acquisition_response_blocked(query)? {
            return Err(AcquisitionError::Unsupported);
        }
        Ok(store
            .mailbox()
            .reserve_acquisition_bytes(account, peer, mode, now, maximum as u64)?)
    })
    .await?;
    *attempted += 1;
    let reply = source.fetch(id, kind, record, index, maximum).await?;
    blocking(store, lease, move |store| {
        use hub_core::{
            codec::encode_canonical_body,
            mailbox::{frame_decode::PayloadStatus, requests::RecordGet},
        };
        let count = u64::try_from(reply.wire_bytes()).map_err(|_| AcquisitionError::Binding)?;
        if reply.frames().len() != 1 {
            return Err(AcquisitionError::Binding);
        }
        let frame = reply.frames().first().ok_or(AcquisitionError::Binding)?;
        let exact = encode_canonical_body(&frame.frame)?;
        if exact.len().checked_add(hub_core::frame::FRAME_HEADER_LEN) != Some(reply.wire_bytes()) {
            return Err(AcquisitionError::Binding);
        }
        store.mailbox().settle_acquisition_bytes(reserved, count)?;
        let expected = RecordGet {
            kind,
            record_id: record,
            page_index: index,
            read_proof: None,
            ext: Default::default(),
        };
        let result = hub_net::protocols::mailbox::MailboxSession::decode_record_get_reply(
            frame, id, &expected,
        );
        if matches!(frame.payload, PayloadStatus::Unknown { .. })
            && matches!(
                result,
                Err(hub_net::protocols::mailbox::ClientError::Unsupported)
            )
        {
            store
                .mailbox()
                .retain_acquisition_response(query, &exact, now)?;
            return Err(AcquisitionError::Unsupported);
        }
        Ok(result?)
    })
    .await
}

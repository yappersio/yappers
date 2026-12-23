use std::sync::Arc;

use hub_core::{
    bounded::BoundedVec,
    codec::{WireBody, encode_canonical_body},
    dm_history::{DmHistoryHello, DmHistoryPage, DmHistoryWant},
    ids::{DeviceId, IrohEndpointId},
    limits::{DM_HISTORY_PAGE_BODY_BYTES, DM_HISTORY_PAGE_ENTRIES},
    message::MessageType,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    FrameByteBudget, HubBiStream, HubDialer, HubProtocol, IrohEndpoint, IrohEndpointAddr,
    read_frame_with_byte_budget, write_frame,
};
use hub_store::LocalIdentity;
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};

use super::{
    DmHistoryError, DmHistorySessionConfig, DmHistorySyncReport, admission, authorization,
};
use crate::{HubApp, sync::AuthorizedPeerContext};

/// How long a session that ended its stream waits for the sibling to acknowledge that end, and
/// a budget-ended one for its last frames to flush and the sibling's stream to drain.
const END_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

// Abort a writer if admission, authority checks or the session deadline fail.
struct WriterTask(JoinHandle<Result<(), DmHistoryError>>);
impl Drop for WriterTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn sync_dm_history_peer(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
    destination: IrohEndpointAddr,
    config: DmHistorySessionConfig,
) -> Result<DmHistorySyncReport, DmHistoryError> {
    config.validate()?;
    if endpoint.id().as_bytes() != identity.iroh_endpoint_id().as_bytes() {
        return Err(DmHistoryError::Identity);
    }
    timeout(config.session_timeout, async {
        let context = authorization::authorize(
            app,
            identity,
            &device,
            IrohEndpointId::from_bytes(*destination.id.as_bytes()),
            Some((peer_device_id, peer_device_generation)),
        )?;
        let mut reservation = app.dm_history_sessions.reserve(
            (peer_device_id, peer_device_generation),
            identity.device_id(),
            identity.device_id(),
        )?;
        reservation.activate().await?;
        let dialer = HubDialer::new(HubProtocol::DmHistory);
        let connection = tokio::select! {
            _ = reservation.cancel.cancelled() => return Err(DmHistoryError::Cancelled),
            connection = dialer.connect(endpoint, destination) => connection?,
        };
        let peer = hub_net::AuthenticatedTransportPeer::from_connection(&connection);
        if peer.endpoint_id() != context.authenticated_endpoint_id() {
            return Err(DmHistoryError::Identity);
        }
        // On success both stream ends were read and this side's acknowledged before the
        // connection is released; dropping it closes it at once.
        let result = tokio::select! {
            _ = reservation.cancel.cancelled() => Err(DmHistoryError::Cancelled),
            result = async {
                let stream = connection.open_bi().await?;
                run(app, identity, &device, context, stream, config).await
            } => result,
        };
        if result.is_err() {
            connection.close(0u8.into(), b"dm history aborted");
        }
        result
    })
    .await
    .map_err(|_| DmHistoryError::Timeout)?
}

pub(super) async fn run(
    app: &HubApp,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    context: AuthorizedPeerContext,
    stream: HubBiStream,
    config: DmHistorySessionConfig,
) -> Result<DmHistorySyncReport, DmHistoryError> {
    authorization::revalidate(app, identity, device, &context)?;
    let (log_id, head_seq) = app.store().message_archive().history_log()?;
    let hello = DmHistoryHello {
        version: WireVersion::new(),
        log_id,
        head_seq,
        ext: Default::default(),
    };
    let (mut send, mut recv) = stream.into_parts();
    // Two queued frames plus the single in-flight write bound plaintext in memory.
    let (writer, mut outgoing) = mpsc::channel::<(MessageType, Vec<u8>)>(2);
    let mut task = WriterTask(tokio::spawn(async move {
        let mut sent = 0_usize;
        while let Some((kind, bytes)) = outgoing.recv().await {
            sent = sent
                .checked_add(
                    bytes
                        .len()
                        .saturating_add(hub_core::frame::FRAME_HEADER_LEN),
                )
                .filter(|sent| *sent <= config.max_session_bytes)
                .ok_or(DmHistoryError::Budget)?;
            write_frame(send.send_mut(), kind, &bytes, config.idle_timeout).await?;
        }
        send.send_mut()
            .finish()
            .map_err(|_| DmHistoryError::Writer)?;
        // Releasing the connection closes it at once, and a close drops whatever of this stream
        // the sibling has not received yet: on a lost or overtaken packet, the end it waits for.
        // Its acknowledgement of the whole stream proves it holds that end. The sibling may close
        // first once it read the end; the session is complete either way.
        let _ = timeout(END_GRACE, send.send_mut().stopped()).await;
        Ok(())
    }));
    queue(&writer, &hello).await?;
    let mut budget = FrameByteBudget::new(config.max_session_bytes);
    let remote_frame = read_frame_with_byte_budget(
        recv.recv_mut(),
        &[MessageType::DmHistoryHello],
        config.idle_timeout,
        &mut budget,
    )
    .await?;
    let remote: DmHistoryHello = remote_frame.decode()?;
    remote.validate_shape()?;
    authorization::revalidate(app, identity, device, &context)?;
    let cursor = app.store().message_archive().history_cursor(
        identity.account_id(),
        context.peer_device_id(),
        context.peer_device_generation(),
        remote.log_id,
    )?;
    if cursor > remote.head_seq {
        return Err(DmHistoryError::InvalidPage("hello head behind this cursor"));
    }
    let mut report = DmHistorySyncReport {
        cursor,
        head: remote.head_seq,
        ..Default::default()
    };
    let mut outstanding = Some(DmHistoryWant {
        version: WireVersion::new(),
        log_id: remote.log_id,
        after_seq: cursor,
        max_entries: DM_HISTORY_PAGE_ENTRIES as u16,
        ext: Default::default(),
    });
    queue(&writer, outstanding.as_ref().expect("first pull")).await?;
    // A slow link ends the batch while what it moved can still be reported as progress; the
    // hard session timeout would count it as a failure and wait out a growing backoff.
    let wind_down = tokio::time::Instant::now() + config.session_timeout / 2;
    let mut served_through = None;
    let mut served_after = None;
    let mut served_final = false;
    let mut received_final = false;
    while !(served_final && received_final) {
        let frame = tokio::select! {
            result = &mut task.0 => {
                match result.map_err(|_| DmHistoryError::Writer)? {
                    Err(DmHistoryError::Budget) => {
                        authorization::revalidate(app, identity, device, &context)?;
                        return Err(budget_error(report, cursor));
                    }
                    Err(error) => return Err(error),
                    Ok(()) => return Err(DmHistoryError::Writer),
                }
            }
            () = tokio::time::sleep_until(wind_down), if has_progress(&report, cursor) => {
                return finish_budget(app, identity, device, &context, writer,
                    &mut task, &mut recv, report, cursor,
                    config.max_session_bytes.saturating_sub(budget.used_bytes())).await;
            }
            frame = read_frame_with_byte_budget(recv.recv_mut(),
                &[MessageType::DmHistoryWant, MessageType::DmHistoryPage],
                config.idle_timeout, &mut budget) => match frame {
                    Ok(frame) => frame,
                    Err(error) => {
                        let local_budget = matches!(&error, hub_net::FrameIoError::Resource(
                            hub_net::ProtocolResourceError::FrameByteLimit));
                        if local_budget || (is_budget_transport_end(&error)
                            && (has_progress(&report, cursor) || report.pages_sent >= config.max_pages
                                || report.pages_received >= config.max_pages))
                        {
                            return finish_budget(app, identity, device, &context, writer,
                                &mut task, &mut recv, report, cursor,
                                config.max_session_bytes.saturating_sub(budget.used_bytes())).await;
                        }
                        return Err(error.into());
                    }
                },
        };
        match frame.header().message_type() {
            MessageType::DmHistoryWant => {
                authorization::revalidate(app, identity, device, &context)?;
                let want: DmHistoryWant = frame.decode()?;
                want.validate_shape()?;
                if want.log_id != log_id {
                    return Err(DmHistoryError::LogChanged);
                }
                if want.after_seq > head_seq {
                    return Err(DmHistoryError::InvalidPage("want past the hello head"));
                }
                if served_final {
                    return Err(DmHistoryError::InvalidPage("want after the final page"));
                }
                if served_through.is_some_and(|through| want.after_seq != through) {
                    return Err(DmHistoryError::InvalidPage("want off the served cursor"));
                }
                // This next Want confirms that the previous response was admitted remotely.
                if served_after.is_some_and(|after| want.after_seq > after) {
                    report.acknowledged_sent_pages += 1;
                }
                // P-SIBLING-MAILBOX-CARRIER: a Want names the sibling's durable cursor in this log.
                app.dm_sibling_confirmations.record(
                    log_id,
                    (context.peer_device_id(), context.peer_device_generation()),
                    want.after_seq,
                );
                if report.pages_sent >= config.max_pages {
                    return finish_budget(
                        app,
                        identity,
                        device,
                        &context,
                        writer,
                        &mut task,
                        &mut recv,
                        report,
                        cursor,
                        config.max_session_bytes.saturating_sub(budget.used_bytes()),
                    )
                    .await;
                }
                served_after = Some(want.after_seq);
                let page = serve_page(app, identity, device, &want, head_seq)?;
                authorization::revalidate(app, identity, device, &context)?;
                served_through = Some(page.next_seq);
                served_final = page.next_seq == head_seq;
                queue(&writer, &page).await?;
                report.pages_sent += 1;
            }
            MessageType::DmHistoryPage => {
                #[cfg(test)]
                super::tests::before_admit_page(app, report.pages_received);
                authorization::revalidate(app, identity, device, &context)?;
                let want = outstanding
                    .take()
                    .ok_or(DmHistoryError::InvalidPage("page without a want"))?;
                if report.pages_received >= config.max_pages {
                    return finish_budget(
                        app,
                        identity,
                        device,
                        &context,
                        writer,
                        &mut task,
                        &mut recv,
                        report,
                        cursor,
                        config.max_session_bytes.saturating_sub(budget.used_bytes()),
                    )
                    .await;
                }
                let page: DmHistoryPage = frame.decode()?;
                validate_page(&page, &want, remote.head_seq, frame.body().len())?;
                let admitted_at_ms =
                    hub_core::time::unix_now_ms().map_err(|_| DmHistoryError::Identity)?;
                // Code review app-sync-dm #3: an entry this device refuses is parked with the
                // page's cursor, as an unknown one is, and the page goes on; only local failures
                // fail it. Archive admission authenticates and seals outside the writer; its
                // atomic pending/group settlement must succeed before the cursor can advance.
                let mut parked = Vec::new();
                for entry in page.entries.as_slice() {
                    // Only the Space reads row is about the own account, and it always is.
                    let own_row =
                        entry.kind == hub_core::dm_history::DmHistoryEntryKind::SPACE_READS;
                    let refused = if (entry.peer == identity.account_id()) != own_row {
                        Some(DmHistoryError::InvalidPage("entry about the own account"))
                    } else {
                        // Admission refuses a reaction by an outsider itself.
                        match entry.decode() {
                            Ok(_) => None,
                            Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                                authorization::revalidate(app, identity, device, &context)?;
                                parked.push(park_entry(
                                    device,
                                    identity,
                                    &context,
                                    remote.log_id,
                                    entry,
                                    admitted_at_ms,
                                    hub_core::FORMAT_LEVEL,
                                )?);
                                continue;
                            }
                            Err(error) => Some(error.into()),
                        }
                    };
                    authorization::revalidate(app, identity, device, &context)?;
                    let applied = match refused {
                        Some(error) => Err(error),
                        None => {
                            admission::apply_entry(
                                app,
                                identity,
                                device,
                                admission::CopySource::Session(&context),
                                entry,
                            )
                            .await
                        }
                    };
                    match applied {
                        Ok(false) => {}
                        Ok(true) => {
                            // A later entry may fail: already committed rows still need a nudge.
                            app.notify_dm_history_changed(identity.account_id());
                            let _ = app.publish_state_invalidation(
                                identity.account_id(),
                                [
                                    crate::StateInvalidationScope::Conversation {
                                        peer_account_id: entry.peer,
                                    },
                                    crate::StateInvalidationScope::Activity,
                                ],
                            );
                        }
                        Err(error) if error.refuses_entry() => {
                            tracing::warn!(
                                %error,
                                seq = entry.seq,
                                "dm history: a refused entry was parked; the page goes on"
                            );
                            parked.push(park_entry(
                                device,
                                identity,
                                &context,
                                remote.log_id,
                                entry,
                                admitted_at_ms,
                                parked_level(&error),
                            )?);
                        }
                        Err(error) => return Err(error),
                    }
                }
                authorization::revalidate(app, identity, device, &context)?;
                let commit_authority = app.validated_sync_frontier(&context)?;
                let parked_any = !parked.is_empty();
                report.cursor = app.store().park_history_and_record_cursor(
                    identity.account_id(),
                    context.peer_device_id(),
                    context.peer_device_generation(),
                    remote.log_id,
                    page.next_seq,
                    &identity,
                    &commit_authority,
                    parked,
                )?;
                if parked_any {
                    app.notify_dm_history_changed(identity.account_id());
                }
                report.imported_entries += page.entries.as_slice().len() as u32;
                report.pages_received += 1;
                received_final = page.next_seq == remote.head_seq;
                if !received_final {
                    let next = DmHistoryWant {
                        after_seq: report.cursor,
                        ..want
                    };
                    queue(&writer, &next).await?;
                    outstanding = Some(next);
                }
            }
            _ => return Err(DmHistoryError::InvalidPage("unexpected frame")),
        }
    }
    drop(writer);
    // Both directions finished their snapshot; trailing frames are invalid. A lost connection is
    // a transport failure, not an invalid sibling.
    recv.recv_mut()
        .read_to_end(0)
        .await
        .map_err(|error| match error {
            iroh::endpoint::ReadToEndError::TooLong => {
                DmHistoryError::InvalidPage("trailing bytes after the final pages")
            }
            error => DmHistoryError::Stream(hub_net::HubStreamError::FinishRead(error)),
        })?;
    (&mut task.0).await.map_err(|_| DmHistoryError::Writer)??;
    report.converged = true;
    // The peer finishes its stream after its final page's cursor is durable: it holds this side's
    // log through the Hello head (P-SIBLING-MAILBOX-CARRIER; its own page budget ending the session
    // also finishes the stream, the limit the design's SC4 notes record).
    app.dm_sibling_confirmations.record(
        log_id,
        (context.peer_device_id(), context.peer_device_generation()),
        head_seq,
    );
    Ok(report)
}

fn is_budget_transport_end(error: &hub_net::FrameIoError) -> bool {
    matches!(
        error,
        hub_net::FrameIoError::ReadHeader(_) | hub_net::FrameIoError::ReadBody(_)
    )
}

fn has_progress(report: &DmHistorySyncReport, initial_cursor: u64) -> bool {
    report.cursor > initial_cursor || report.acknowledged_sent_pages > 0
}

fn budget_error(report: DmHistorySyncReport, initial_cursor: u64) -> DmHistoryError {
    if has_progress(&report, initial_cursor) {
        DmHistoryError::BudgetExhausted(report)
    } else {
        DmHistoryError::Budget
    }
}

#[allow(clippy::too_many_arguments)]
async fn finish_budget(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    context: &AuthorizedPeerContext,
    writer: mpsc::Sender<(MessageType, Vec<u8>)>,
    task: &mut WriterTask,
    recv: &mut hub_net::HubRecvStream,
    report: DmHistorySyncReport,
    initial_cursor: u64,
    remaining_bytes: usize,
) -> Result<DmHistorySyncReport, DmHistoryError> {
    authorization::revalidate(app, identity, device, context)?;
    drop(writer);
    // Flush the pending Want acknowledgement and FIN, until the sibling acknowledged them, before
    // closing this bounded batch.
    let _ = timeout(END_GRACE, &mut task.0).await;
    // A remote page already in flight is discarded, never admitted or counted as progress.
    let drain_limit = remaining_bytes
        .min(hub_core::limits::DM_HISTORY_WANT_BODY_BYTES + hub_core::frame::FRAME_HEADER_LEN);
    let _ = timeout(END_GRACE, recv.recv_mut().read_to_end(drain_limit)).await;
    authorization::revalidate(app, identity, device, context)?;
    Err(budget_error(report, initial_cursor))
}

async fn queue<T: WireBody>(
    writer: &mpsc::Sender<(MessageType, Vec<u8>)>,
    body: &T,
) -> Result<(), DmHistoryError> {
    writer
        .send((T::MESSAGE_TYPE, encode_canonical_body(body)?))
        .await
        .map_err(|_| DmHistoryError::Writer)
}

fn serve_page(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    want: &DmHistoryWant,
    head: u64,
) -> Result<DmHistoryPage, DmHistoryError> {
    let stored = app.store().message_archive().history_page(
        identity.account_id(),
        want.after_seq,
        usize::from(want.max_entries),
        DM_HISTORY_PAGE_BODY_BYTES,
    )?;
    if stored.log_id != want.log_id {
        return Err(DmHistoryError::LogChanged);
    }
    let mut page = DmHistoryPage {
        version: WireVersion::new(),
        log_id: want.log_id,
        entries: BoundedVec::new(Vec::new()).expect("empty bounded page"),
        next_seq: stored.next_seq.min(head),
        head_seq: head,
        ext: Default::default(),
    };
    let mut entries = Vec::<hub_core::dm_history::DmHistoryEntry>::new();
    // The bounded vector has <=64 rows, so its length prefix remains one byte. All
    // other page fields stay fixed while entries are selected. Measure each row once.
    let mut encoded_bytes = encode_canonical_body(&page)?.len();
    for entry in &stored.entries {
        if entry.history_seq() > head {
            break;
        }
        // Code review app-sync-dm #3: a row this device cannot open is left out, not the page.
        let encoded = match app.message_history().history_entry(device, entry) {
            Ok(encoded) => encoded,
            Err(error) => {
                tracing::warn!(
                    %error,
                    seq = entry.history_seq(),
                    "dm history: an unreadable row was left out of the page"
                );
                continue;
            }
        };
        let row_bytes = postcard::experimental::serialized_size(&encoded)
            .map_err(hub_core::codec::CanonicalWireError::Encode)?;
        if encoded_bytes.saturating_add(row_bytes) > DM_HISTORY_PAGE_BODY_BYTES {
            page.next_seq = entries
                .last()
                .map(|entry| entry.seq)
                .ok_or(DmHistoryError::InvalidPage("entry larger than a page"))?;
            break;
        }
        encoded_bytes += row_bytes;
        entries.push(encoded);
    }
    page.entries = BoundedVec::new(entries).expect("store bounded page");
    page.validate_shape()?;
    Ok(page)
}

/// The format level a refused entry is parked under: one below this build's for a peer's edit
/// not due yet, so the owned replay (`super::parked`) admits it once it is due, and keeps it
/// while it is still refused; this build's for an entry no retry admits.
fn parked_level(error: &DmHistoryError) -> u32 {
    match error {
        DmHistoryError::Store(hub_store::MessageArchiveStoreError::EditNotDue { .. }) => {
            hub_core::FORMAT_LEVEL - 1
        }
        _ => hub_core::FORMAT_LEVEL,
    }
}

/// `entry` sealed for the parked-history table under its sibling source, at `format_level`.
fn park_entry(
    device: &Arc<DeviceKeyBundle>,
    identity: LocalIdentity,
    context: &AuthorizedPeerContext,
    log_id: hub_core::dm_history::DmHistoryLogId,
    entry: &hub_core::dm_history::DmHistoryEntry,
    admitted_at_ms: u64,
    format_level: u32,
) -> Result<hub_store::PreparedParkedHistory, DmHistoryError> {
    Ok(hub_store::PreparedParkedHistory::new(
        device,
        hub_crypto::local_history::LocalHistoryScope {
            account: identity.account_id(),
            local_device: identity.device_id(),
            local_generation: identity.device_generation(),
            sibling_device: context.peer_device_id(),
            sibling_generation: context.peer_device_generation(),
            sibling_endpoint: context.authenticated_endpoint_id(),
            log_id,
            seq: entry.seq,
            peer: entry.peer,
        },
        entry,
        admitted_at_ms,
        format_level,
        &mut hub_crypto::OsEntropy,
    )?)
}

fn validate_page(
    page: &DmHistoryPage,
    want: &DmHistoryWant,
    head: u64,
    bytes: usize,
) -> Result<(), DmHistoryError> {
    page.validate_shape()?;
    let failed = if bytes > DM_HISTORY_PAGE_BODY_BYTES {
        "page over the body limit"
    } else if page.log_id != want.log_id {
        "page of another log"
    } else if page.head_seq != head {
        "page head off the hello head"
    } else if page.next_seq < want.after_seq {
        "page cursor behind the want"
    } else if page.entries.as_slice().len() > usize::from(want.max_entries) {
        "page over the wanted entries"
    } else if page
        .entries
        .as_slice()
        .iter()
        .any(|entry| entry.seq <= want.after_seq)
    {
        "page entry at or before the want"
    } else if page.next_seq == want.after_seq && page.next_seq != head {
        "empty page short of the head"
    } else {
        return Ok(());
    };
    Err(DmHistoryError::InvalidPage(failed))
}

#[cfg(test)]
mod bounds_tests {
    use super::*;

    #[test]
    fn running_page_size_matches_wire_at_sequence_and_count_boundaries() {
        use hub_core::dm_history::{DecodedDmHistoryEntry, DmHistoryDelete};
        let mut body = page();
        body.next_seq = u64::MAX;
        body.head_seq = u64::MAX;
        let mut expected = encode_canonical_body(&body).unwrap().len();
        let mut entries = Vec::new();
        for index in 0..DM_HISTORY_PAGE_ENTRIES {
            let entry = hub_core::dm_history::DmHistoryEntry::encode(
                126 + index as u64,
                hub_core::ids::AccountId::from_bytes([2; 32]),
                &DecodedDmHistoryEntry::Delete(DmHistoryDelete {
                    target: hub_core::ids::DeliveryId::from_bytes([3; 16]),
                    direction: hub_core::wire::ActivityDirection::SENT,
                    deleted_at_ms: 128 + index as u64,
                    ext: Default::default(),
                }),
            )
            .unwrap();
            expected += postcard::experimental::serialized_size(&entry).unwrap();
            entries.push(entry);
            body.entries = BoundedVec::new(entries.clone()).unwrap();
            assert_eq!(encode_canonical_body(&body).unwrap().len(), expected);
        }
    }

    fn want() -> DmHistoryWant {
        DmHistoryWant {
            version: WireVersion::new(),
            log_id: [1; 16],
            after_seq: 4,
            max_entries: 1,
            ext: Default::default(),
        }
    }
    fn page() -> DmHistoryPage {
        DmHistoryPage {
            version: WireVersion::new(),
            log_id: [1; 16],
            entries: BoundedVec::new(Vec::new()).unwrap(),
            next_seq: 6,
            head_seq: 6,
            ext: Default::default(),
        }
    }

    #[test]
    fn malformed_frames_are_not_reclassified_as_budget_continuation() {
        assert!(!is_budget_transport_end(
            &hub_net::FrameIoError::UnexpectedMessageType {
                actual: MessageType::DmHistoryHello,
            }
        ));
        assert!(!is_budget_transport_end(&hub_net::FrameIoError::Frame(
            hub_core::frame::FrameError::InvalidMagic
        )));
        assert!(!is_budget_transport_end(&hub_net::FrameIoError::Frame(
            hub_core::frame::FrameError::BodyTooLarge {
                message_type: MessageType::DmHistoryPage,
                actual: DM_HISTORY_PAGE_BODY_BYTES + 1,
                max: DM_HISTORY_PAGE_BODY_BYTES,
            }
        )));
        assert!(!is_budget_transport_end(
            &hub_net::FrameIoError::ReadTimeout
        ));
        assert!(is_budget_transport_end(&hub_net::FrameIoError::ReadHeader(
            iroh::endpoint::ReadExactError::FinishedEarly(0)
        )));
    }

    #[test]
    fn rejects_wrong_log_nonadvancing_cursor_and_oversized_page() {
        let want = want();
        let failed = |page: &DmHistoryPage, bytes| match validate_page(page, &want, 6, bytes) {
            Err(DmHistoryError::InvalidPage(check)) => check,
            result => panic!("expected an invalid page, got {result:?}"),
        };
        let mut bad = page();
        bad.log_id = [2; 16];
        assert_eq!(failed(&bad, 30), "page of another log");
        let mut bad = page();
        bad.next_seq = 4;
        assert_eq!(failed(&bad, 30), "empty page short of the head");
        let mut bad = page();
        bad.head_seq = 7;
        assert_eq!(failed(&bad, 30), "page head off the hello head");
        assert_eq!(
            failed(&page(), DM_HISTORY_PAGE_BODY_BYTES + 1),
            "page over the body limit"
        );
        assert!(validate_page(&page(), &want, 6, 30).is_ok());
    }
}

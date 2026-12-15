//! #182: the requester's side of an approved transfer.
//!
//! One pull dials the friend's devices (the signing device first), shows the stored grant in
//! `HELLO`, and asks for pages from the stored cursor. Every applied page persists the cursor,
//! so a dropped link resumes where it stopped on the next trigger. The responder-side work
//! permit named by the spec ([`ResponderProtocol::DmHistoryShare`]) also bounds this device's
//! own grant checks and admissions.

use std::{collections::BTreeMap, sync::Arc};

use hub_core::{
    dm_history_share::{
        DmHistoryShareCloseCode, DmHistoryShareCursor, DmHistoryShareFrame, DmHistoryShareHello,
        DmHistoryShareKind, DmHistorySharePayload, DmHistoryShareWant, SignedDmHistoryShareGrant,
    },
    ids::AccountId,
    message::MessageType,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{HubDialer, HubProtocol, IrohEndpoint, read_frame, write_frame};
use hub_store::{LocalIdentity, OutgoingShare, OutgoingShareState};
use tokio::{
    sync::broadcast::error::TryRecvError,
    time::{Duration, Instant, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, dm_history, responder_work::ResponderProtocol};

/// One page asks for the most entries a share page carries.
const PAGE_ENTRIES: u16 = 64;
/// One pull applies at most this many pages, as the sibling DM-history session does; the stored
/// cursor keeps the rest for the next trigger.
const MAX_PULL_PAGES: u32 = 64;
/// The matching entry budget for one pull, so an oversized page cannot get around the page cap.
const MAX_PULL_ENTRIES: u32 = MAX_PULL_PAGES * PAGE_ENTRIES as u32;
/// A frame this pull waits for; a silent device is retried from the stored cursor.
const FRAME_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(test)]
static PULL_ATTEMPTS: std::sync::Mutex<BTreeMap<[u8; 16], u64>> =
    std::sync::Mutex::new(BTreeMap::new());

#[cfg(test)]
fn note_pull_attempt(request_id: [u8; 16]) {
    let mut attempts = PULL_ATTEMPTS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    *attempts.entry(request_id).or_default() += 1;
}

/// How many times a share pull of `request_id` dialed a device.
#[cfg(test)]
pub(crate) fn pull_attempts_for_test(request_id: [u8; 16]) -> u64 {
    PULL_ATTEMPTS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&request_id)
        .copied()
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) fn reset_pull_attempts_for_test(request_id: [u8; 16]) {
    PULL_ATTEMPTS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&request_id);
}

/// What one pull did. `retry` means the row stays `getting` for the next trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PullReport {
    pub imported: u32,
    pub state: OutgoingShareState,
    pub retry: bool,
    /// A page arrived in this session, so a retry starts from a fresh backoff.
    pub advanced: bool,
}

/// Pulls `peer_account`'s approved share from its devices, one device at a time.
pub(crate) async fn pull_share(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    peer_account: AccountId,
    cancel: &CancellationToken,
) -> Result<Option<PullReport>, dm_history::DmHistoryError> {
    if app.store().local_identity()? != Some(identity) {
        return Err(dm_history::DmHistoryError::Identity);
    }
    let Some(row) = app
        .store()
        .dm_history_share_outgoing(identity.account_id(), peer_account)?
    else {
        return Ok(None);
    };
    if row.state != OutgoingShareState::Getting {
        return Ok(None);
    }
    let Some(grant) = row.grant.clone() else {
        return Ok(None);
    };
    let now = hub_core::time::unix_now_ms().map_err(|_| dm_history::DmHistoryError::Identity)?;
    if now >= grant.unsigned.expires_at_ms {
        return finish_expired(app, &row);
    }
    let mut candidates = crate::delivery_retry::recipient_devices::refresh_candidates(
        app,
        identity.account_id(),
        peer_account,
        now,
    )
    .map_err(|_| dm_history::DmHistoryError::Identity)?;
    // The approving device first, then the friend's other current devices.
    candidates.sort_by_key(|candidate| {
        candidate.device_id != grant.unsigned.signer_device_id
            || candidate.generation != grant.unsigned.signer_device_generation
    });
    if candidates.is_empty() {
        return Ok(Some(retry_report(&row, false)));
    }
    let mut every_device_gone = true;
    for candidate in candidates {
        let pulled = pull_device(
            app,
            endpoint,
            &device,
            identity,
            peer_account,
            &grant,
            candidate.device_id,
            candidate.destination.clone(),
            cancel,
        )
        .await;
        let result = match pulled {
            Ok(result) => result,
            // A drop, a refused dial or a timeout moves on to the next device: the approving
            // device may be offline while another current one can serve.
            Err(
                dm_history::DmHistoryError::Connect(_)
                | dm_history::DmHistoryError::Stream(_)
                | dm_history::DmHistoryError::Frame(_)
                | dm_history::DmHistoryError::Timeout,
            ) => {
                every_device_gone = false;
                continue;
            }
            Err(error) => return Err(error),
        };
        match result {
            DeviceResult::Done(row) => return Ok(Some(done_report(&row))),
            DeviceResult::Gone => continue,
            DeviceResult::Retry { row, page_arrived } => {
                return Ok(Some(retry_report(&row, page_arrived)));
            }
            DeviceResult::Expired(row) => return finish_expired(app, &row),
            // A Cancel or a newer request took the row; nothing is written or published.
            DeviceResult::Cancelled => return Ok(None),
        }
    }
    // The last device may have advanced the cursor before saying GONE; keep that progress.
    let row = app
        .store()
        .dm_history_share_outgoing(identity.account_id(), peer_account)?
        .unwrap_or(row);
    if every_device_gone {
        tracing::info!(
            imported = row.imported,
            "dm history share: every friend device answered GONE; the transfer ends"
        );
        finish_ended(app, &row)
    } else {
        Ok(Some(retry_report(&row, false)))
    }
}

/// What one friend device answered.
enum DeviceResult {
    Done(OutgoingShare),
    Gone,
    Retry {
        row: OutgoingShare,
        page_arrived: bool,
    },
    Expired(OutgoingShare),
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
async fn pull_device(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    identity: LocalIdentity,
    peer_account: AccountId,
    grant: &SignedDmHistoryShareGrant,
    server_device_id: hub_core::ids::DeviceId,
    destination: hub_net::IrohEndpointAddr,
    cancel: &CancellationToken,
) -> Result<DeviceResult, dm_history::DmHistoryError> {
    // The grant is this row's, admitted against the friendship when it arrived; unfriending or
    // blocking deletes the row, so only its binding and the current friend gate are checked
    // again. A re-sync acceptance after the grant does not void it (real network rank 38).
    match grant_binding(app, identity, device, peer_account, grant)? {
        Binding::Current => {}
        Binding::Gone(reason) => {
            tracing::info!(
                reason,
                "dm history share: the grant is not usable here; not dialing"
            );
            return Ok(DeviceResult::Gone);
        }
        Binding::Unsettled(reason) => {
            tracing::info!(
                reason,
                "dm history share: the friend's state is settling; trying later"
            );
            let Some(row) = app
                .store()
                .dm_history_share_outgoing(identity.account_id(), peer_account)?
            else {
                return Ok(DeviceResult::Cancelled);
            };
            return Ok(DeviceResult::Retry {
                row,
                page_arrived: false,
            });
        }
    }
    #[cfg(test)]
    note_pull_attempt(grant.unsigned.grant_id);
    let connection = HubDialer::new(HubProtocol::DmHistoryShare)
        .connect(endpoint, destination)
        .await?;
    let stream = connection.open_bi().await?;
    let (mut send, mut recv) = stream.into_parts();
    let hello = DmHistoryShareHello {
        grant: grant.clone(),
        ext: Default::default(),
    };
    write_frame(
        send.send_mut(),
        MessageType::DmHistoryShare,
        &hub_core::codec::encode_canonical_body(&DmHistoryShareFrame::hello(
            grant.unsigned.grant_id,
            &hello,
        )?)?,
        FRAME_TIMEOUT,
    )
    .await?;
    let mut page_arrived = false;
    let mut pages_pulled = 0_u32;
    let mut entries_pulled = 0_u32;
    loop {
        let Some(row) = app
            .store()
            .dm_history_share_outgoing(identity.account_id(), peer_account)?
        else {
            return Ok(DeviceResult::Cancelled);
        };
        if row.state != OutgoingShareState::Getting {
            return Ok(DeviceResult::Cancelled);
        }
        if pages_pulled >= MAX_PULL_PAGES || entries_pulled >= MAX_PULL_ENTRIES {
            return Ok(DeviceResult::Retry { row, page_arrived });
        }
        let now =
            hub_core::time::unix_now_ms().map_err(|_| dm_history::DmHistoryError::Identity)?;
        if now >= grant.unsigned.expires_at_ms {
            return Ok(DeviceResult::Expired(row));
        }
        // The local work of one page is bounded by the responder-side permit; it is never held
        // across the frame wait below.
        let Some(_work) = app
            .responder_work
            .admit(ResponderProtocol::DmHistoryShare)
            .await
        else {
            return Ok(DeviceResult::Retry { row, page_arrived });
        };
        match grant_binding(app, identity, device, peer_account, grant)? {
            Binding::Current => {}
            Binding::Gone(reason) => {
                tracing::info!(reason, "dm history share: the grant ended mid-transfer");
                return Ok(DeviceResult::Gone);
            }
            Binding::Unsettled(reason) => {
                tracing::info!(
                    reason,
                    "dm history share: the friend's state is settling mid-transfer; trying later"
                );
                return Ok(DeviceResult::Retry { row, page_arrived });
            }
        }
        let after = resume_cursor(&row, server_device_id);
        drop(_work);
        write_frame(
            send.send_mut(),
            MessageType::DmHistoryShare,
            &hub_core::codec::encode_canonical_body(&DmHistoryShareFrame::want(
                grant.unsigned.grant_id,
                &DmHistoryShareWant {
                    after,
                    max_entries: PAGE_ENTRIES,
                    ext: Default::default(),
                },
            )?)?,
            FRAME_TIMEOUT,
        )
        .await?;
        // R-M2: a skipped frame answers nothing, so the answer to this WANT is read next; no
        // second WANT goes out, which would shift every later answer by one.
        let frame = loop {
            let frame = tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(DeviceResult::Cancelled),
                frame = timeout(
                    FRAME_TIMEOUT,
                    read_frame(
                        recv.recv_mut(),
                        &[MessageType::DmHistoryShare],
                        FRAME_TIMEOUT,
                    ),
                ) => match frame {
                    Ok(Ok(frame)) => frame,
                    _ => {
                        return Ok(DeviceResult::Retry { row, page_arrived });
                    }
                },
            };
            match frame.decode::<DmHistoryShareFrame>() {
                Ok(frame) => break frame,
                Err(hub_net::FrameIoError::Canonical(
                    hub_core::codec::CanonicalWireError::Unknown(part),
                )) if !part.is_critical() => {}
                Err(error) => return Err(error.into()),
            }
        };
        if frame.grant_id != grant.unsigned.grant_id
            || frame.kind != DmHistoryShareKind::PAGE && frame.kind != DmHistoryShareKind::CLOSE
        {
            return Err(dm_history::DmHistoryError::InvalidPage("share frame"));
        }
        match frame.payload()? {
            DmHistorySharePayload::Close(close) => {
                return Ok(match close.code {
                    DmHistoryShareCloseCode::GONE => {
                        tracing::info!(
                            page_arrived,
                            "dm history share: a friend device answered GONE"
                        );
                        DeviceResult::Gone
                    }
                    _ => DeviceResult::Retry { row, page_arrived },
                });
            }
            DmHistorySharePayload::Page(page) => {
                // A cursor that does not move strictly below the one just sent would repeat
                // this page forever; it ends this device like GONE.
                match (page.done, page.next) {
                    (true, Some(_)) => {
                        return Err(dm_history::DmHistoryError::InvalidPage(
                            "done page with a cursor",
                        ));
                    }
                    (false, None) => {
                        return Err(dm_history::DmHistoryError::InvalidPage(
                            "page without a cursor or an end",
                        ));
                    }
                    (false, Some(next))
                        if after.is_some_and(|after| !cursor_below(next, after)) =>
                    {
                        tracing::info!("dm history share: a friend's page cursor did not move");
                        return Ok(DeviceResult::Gone);
                    }
                    _ => {}
                }
                let Some(_work) = app
                    .responder_work
                    .admit(ResponderProtocol::DmHistoryShare)
                    .await
                else {
                    return Ok(DeviceResult::Retry { row, page_arrived });
                };
                match grant_binding(app, identity, device, peer_account, grant)? {
                    Binding::Current => {}
                    Binding::Gone(reason) => {
                        tracing::info!(reason, "dm history share: the grant ended with a page");
                        return Ok(DeviceResult::Gone);
                    }
                    Binding::Unsettled(reason) => {
                        tracing::info!(
                            reason,
                            "dm history share: the friend's state is settling; trying later"
                        );
                        return Ok(DeviceResult::Retry { row, page_arrived });
                    }
                }
                let page_entries = u32::try_from(page.entries.as_slice().len()).unwrap_or(u32::MAX);
                if entries_pulled.saturating_add(page_entries) > MAX_PULL_ENTRIES {
                    return Ok(DeviceResult::Retry { row, page_arrived });
                }
                let mut imported = 0_u32;
                for entry in page.entries.as_slice() {
                    if dm_history::admission::apply_friend_entry(
                        app, identity, device, grant, entry,
                    )
                    .await?
                    {
                        imported = imported.saturating_add(1);
                    }
                }
                drop(_work);
                let mut row = row;
                row.server_device_id = Some(server_device_id);
                row.cursor = page.next;
                row.imported = row.imported.saturating_add(imported);
                if page.done {
                    row.state = OutgoingShareState::Done;
                    if !app.store().commit_dm_history_share_pull(&row)? {
                        return Ok(DeviceResult::Cancelled);
                    }
                    publish(app, identity.account_id(), peer_account);
                    // 0.0.3 review H5: the last page refreshes the open conversation and the
                    // activity like every other page, or a one-page share showed Done while
                    // the chat stayed as it was until something else moved it.
                    if imported > 0 {
                        let _ = app.publish_state_invalidation(
                            identity.account_id(),
                            [
                                crate::StateInvalidationScope::Conversation {
                                    peer_account_id: peer_account,
                                },
                                crate::StateInvalidationScope::Activity,
                            ],
                        );
                    }
                    let _ = send.send_mut().finish();
                    return Ok(DeviceResult::Done(row));
                }
                // Persist the cursor after every applied page; a crash here re-reads a page
                // whose entries dedupe as already here.
                if !app.store().commit_dm_history_share_pull(&row)? {
                    return Ok(DeviceResult::Cancelled);
                }
                pages_pulled = pages_pulled.saturating_add(1);
                entries_pulled = entries_pulled.saturating_add(page_entries);
                page_arrived = true;
                publish(app, identity.account_id(), peer_account);
                let _ = app.publish_state_invalidation(
                    identity.account_id(),
                    [
                        crate::StateInvalidationScope::Conversation {
                            peer_account_id: peer_account,
                        },
                        crate::StateInvalidationScope::Activity,
                    ],
                );
            }
            _ => return Err(dm_history::DmHistoryError::InvalidPage("share payload")),
        }
    }
}

/// Whether `next` moves strictly past `after`: an older message, or further into the same
/// app's updates ([`DmHistoryShareCursor::moves_past`]).
fn cursor_below(next: DmHistoryShareCursor, after: DmHistoryShareCursor) -> bool {
    next.moves_past(after)
}

/// The cursor a WANT starts from: the stored one on the same device, or one millisecond's rows
/// on a different one.
fn resume_cursor(
    row: &OutgoingShare,
    server_device_id: hub_core::ids::DeviceId,
) -> Option<DmHistoryShareCursor> {
    row.cursor.map(|cursor| {
        if row.server_device_id == Some(server_device_id) {
            cursor
        } else {
            DmHistoryShareCursor {
                created_at_ms: cursor.created_at_ms,
                seq: u64::MAX,
                app: None,
            }
        }
    })
}

/// Whether the stored grant still holds: this account's device signed it, this device asked,
/// the friendship still stands, and the grant started after that friendship and any lifted block.
/// Whether the grant can be used now: [`Binding::Unsettled`] while the friend's manifest
/// waits for a refresh or its contact state cannot be read, which a later pull clears; a
/// restored device's friend often needs one (real network rank 38, round 9).
enum Binding {
    Current,
    Gone(&'static str),
    Unsettled(&'static str),
}

/// The grant's own binding and the current friend gate, checked before the session and again
/// before every page.
fn grant_binding(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    peer_account: AccountId,
    grant: &SignedDmHistoryShareGrant,
) -> Result<Binding, dm_history::DmHistoryError> {
    let unsigned = &grant.unsigned;
    if unsigned.owner_account_id != peer_account
        || unsigned.requester_account_id != identity.account_id()
        || unsigned.requester_device_id != identity.device_id()
        || unsigned.requester_device_generation != identity.device_generation()
        || unsigned.requester_device_id != device.device_id()
        || unsigned.requester_device_generation != device.generation()
    {
        return Ok(Binding::Gone("grant binding"));
    }
    let manifest = match crate::delivery_retry::recipient_devices::current_manifest(
        app,
        identity.account_id(),
        peer_account,
    ) {
        Ok(manifest) => manifest,
        Err(_) => return Ok(Binding::Unsettled("friend manifest not current")),
    };
    let Some(signer) = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.signer_device_id
                && entry.device_generation == unsigned.signer_device_generation
        })
    else {
        return Ok(Binding::Gone("grant signer not in the friend's manifest"));
    };
    if hub_crypto::verify_dm_history_share_grant_signature(signer.signing_public_key, grant)
        .is_err()
    {
        return Ok(Binding::Gone("grant signature"));
    }
    Ok(
        match crate::dm_history_share::contact_is_friend(app, identity.account_id(), peer_account) {
            Ok(true) => Binding::Current,
            Ok(false) => Binding::Gone("not a current friend"),
            Err(_) => Binding::Unsettled("friend state unreadable"),
        },
    )
}

fn done_report(row: &OutgoingShare) -> PullReport {
    PullReport {
        imported: row.imported,
        state: OutgoingShareState::Done,
        retry: false,
        advanced: true,
    }
}

fn retry_report(row: &OutgoingShare, advanced: bool) -> PullReport {
    PullReport {
        imported: row.imported,
        state: row.state,
        retry: true,
        advanced,
    }
}

/// The grant's lifetime ran out: keep what arrived; a pull that took nothing expired. A
/// cancelled row is not brought back.
fn finish_expired(
    app: &HubApp,
    row: &OutgoingShare,
) -> Result<Option<PullReport>, dm_history::DmHistoryError> {
    let mut row = row.clone();
    row.state = if row.imported == 0 {
        OutgoingShareState::Expired
    } else {
        OutgoingShareState::Ended
    };
    if !app.store().commit_dm_history_share_pull(&row)? {
        return Ok(None);
    }
    publish(app, row.account_id, row.peer_account_id);
    Ok(Some(PullReport {
        imported: row.imported,
        state: row.state,
        retry: false,
        advanced: false,
    }))
}

/// No friend device will serve this grant: the transfer ends with what already arrived. A
/// cancelled row is not brought back.
fn finish_ended(
    app: &HubApp,
    row: &OutgoingShare,
) -> Result<Option<PullReport>, dm_history::DmHistoryError> {
    let mut row = row.clone();
    row.state = OutgoingShareState::Ended;
    if !app.store().commit_dm_history_share_pull(&row)? {
        return Ok(None);
    }
    publish(app, row.account_id, row.peer_account_id);
    Ok(Some(PullReport {
        imported: row.imported,
        state: row.state,
        retry: false,
        advanced: false,
    }))
}

fn publish(app: &HubApp, account_id: AccountId, peer_account_id: AccountId) {
    let _ = app.publish_state_invalidation(
        account_id,
        [crate::StateInvalidationScope::DmHistoryShare { peer_account_id }],
    );
}

/// The first wait after a pull that answered nothing, doubled per failure up to an hour.
const RETRY_FIRST: Duration = Duration::from_secs(15);
const RETRY_CAP: Duration = Duration::from_secs(3_600);

/// One peer's retry schedule. A page that arrived wakes the pull at once; a failure without one
/// waits on the doubling schedule.
struct PeerSchedule {
    request_id: [u8; 16],
    failures: u32,
    next_attempt: Option<Instant>,
}

impl PeerSchedule {
    fn new(request_id: [u8; 16]) -> Self {
        Self {
            request_id,
            failures: 0,
            next_attempt: None,
        }
    }

    /// A pull that answered nothing backs off; a retry after a page starts over.
    fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.next_attempt = Some(
            Instant::now()
                + crate::backoff::capped_doubling(self.failures, RETRY_FIRST, 16, RETRY_CAP),
        );
    }

    fn page_arrived(&mut self) {
        self.failures = 0;
        self.next_attempt = None;
    }

    /// A peer-ready, route or new-grant wake: retry now and start the schedule over.
    fn wake(&mut self) {
        self.failures = 0;
        self.next_attempt = None;
    }
}

/// The app-start and friend-online trigger of every approved pull still `getting`. Each peer
/// waits on its own backoff; only its `DmHistoryPeerReady`, a new grant row or a route change
/// wakes it early. Every queued event is drained before a scan, so a page's own invalidations
/// never start another pull.
pub struct DmHistoryShareRuntime {
    cancel: tokio_util::sync::CancellationToken,
    join: tokio::task::JoinHandle<()>,
}

impl DmHistoryShareRuntime {
    pub fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
    ) -> Self {
        let cancel = tokio_util::sync::CancellationToken::new();
        let cancellation = cancel.clone();
        let join = tokio::spawn(run(app, endpoint, identity, device, cancellation));
        Self { cancel, join }
    }

    pub async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        self.join.await
    }
}

async fn run(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    cancel: tokio_util::sync::CancellationToken,
) {
    let account = identity.account_id();
    let mut events = app.subscribe_state_invalidations();
    let mut schedules = BTreeMap::<AccountId, PeerSchedule>::new();
    loop {
        // Drain the queue before the scan: a pull's own page invalidations must not start it
        // again, and a burst of events is one scan, not one redial each.
        loop {
            match events.try_recv() {
                Ok(event) => wake_for_event(&app, account, &event, &mut schedules),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Lagged(_)) => {
                    for schedule in schedules.values_mut() {
                        schedule.wake();
                    }
                }
                Err(TryRecvError::Closed) => return,
            }
        }
        let rows = app
            .store()
            .dm_history_share_getting(account)
            .unwrap_or_default();
        schedules.retain(|peer, schedule| {
            rows.iter()
                .any(|row| row.peer_account_id == *peer && row.request_id == schedule.request_id)
        });
        for row in &rows {
            schedules
                .entry(row.peer_account_id)
                .or_insert_with(|| PeerSchedule::new(row.request_id));
        }
        let now = Instant::now();
        let mut next = None;
        for row in rows {
            let peer = row.peer_account_id;
            if let Some(schedule) = schedules.get(&peer)
                && let Some(at) = schedule.next_attempt
                && at > now
            {
                next = Some(next.map_or(at, |current: Instant| current.min(at)));
                continue;
            }
            // One failing pull never stops the other contacts' pulls.
            let pulled = pull_share(
                &app,
                &endpoint,
                identity,
                Arc::clone(&device),
                peer,
                &cancel,
            )
            .await;
            match pulled {
                Ok(Some(report)) if report.advanced => {
                    if let Some(schedule) = schedules.get_mut(&peer) {
                        schedule.page_arrived();
                    }
                }
                Ok(Some(report)) if report.retry => {
                    if let Some(schedule) = schedules.get_mut(&peer) {
                        schedule.failed();
                    }
                }
                Ok(Some(_)) | Ok(None) => {
                    schedules.remove(&peer);
                }
                Err(_) => {
                    if let Some(schedule) = schedules.get_mut(&peer) {
                        schedule.failed();
                    }
                }
            }
            if let Some(at) = schedules
                .get(&peer)
                .and_then(|schedule| schedule.next_attempt)
            {
                next = Some(next.map_or(at, |current: Instant| current.min(at)));
            }
        }
        let wait = next.map_or(Duration::from_secs(3_600), |at| {
            at.saturating_duration_since(Instant::now())
        });
        tokio::select! {
            () = cancel.cancelled() => break,
            () = tokio::time::sleep(wait) => {}
            event = events.recv() => {
                match event {
                    Ok(event) => wake_for_event(&app, account, &event, &mut schedules),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        for schedule in schedules.values_mut() {
                            schedule.wake();
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

/// Wakes exactly the peers a change can make newly reachable: a `DmHistoryPeerReady` device of
/// one peer, that peer's new grant row, or every peer on a route change. One's own page events
/// name the same request and leave its backoff alone.
fn wake_for_event(
    app: &HubApp,
    account: AccountId,
    event: &crate::state_invalidation::StateInvalidation,
    schedules: &mut BTreeMap<AccountId, PeerSchedule>,
) {
    if event.account_id != account {
        return;
    }
    for scope in event.scopes.as_slice() {
        match scope {
            crate::StateInvalidationScope::NetworkRoutes => {
                for schedule in schedules.values_mut() {
                    schedule.wake();
                }
            }
            crate::StateInvalidationScope::DmHistoryPeerReady { device_id, .. } => {
                let peers: Vec<AccountId> = schedules
                    .keys()
                    .copied()
                    .filter(|peer| peer_has_device(app, account, *peer, *device_id))
                    .collect();
                for peer in peers {
                    if let Some(schedule) = schedules.get_mut(&peer) {
                        schedule.wake();
                    }
                }
            }
            crate::StateInvalidationScope::DmHistoryShare { peer_account_id } => {
                let Ok(Some(row)) = app
                    .store()
                    .dm_history_share_outgoing(account, *peer_account_id)
                else {
                    continue;
                };
                if row.state != OutgoingShareState::Getting {
                    continue;
                }
                match schedules.get_mut(peer_account_id) {
                    Some(schedule) if schedule.request_id == row.request_id => {}
                    Some(schedule) => *schedule = PeerSchedule::new(row.request_id),
                    None => {
                        schedules.insert(*peer_account_id, PeerSchedule::new(row.request_id));
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether `device_id` is one of `peer`'s current devices.
fn peer_has_device(
    app: &HubApp,
    account: AccountId,
    peer: AccountId,
    device_id: hub_core::ids::DeviceId,
) -> bool {
    crate::delivery_retry::recipient_devices::current_manifest(app, account, peer).is_ok_and(
        |manifest| {
            manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| entry.device_id == device_id)
        },
    )
}

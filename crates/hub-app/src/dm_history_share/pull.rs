//! #182: the requester's side of an approved transfer.
//!
//! One pull dials the friend's devices (the signing device first), shows the stored grant in
//! `HELLO`, and asks for pages from the stored cursor. Every applied page persists the cursor,
//! so a dropped link resumes where it stopped on the next trigger. The responder-side work
//! permit named by the spec ([`ResponderProtocol::DmHistoryShare`]) also bounds this device's
//! own grant checks and admissions.

use std::sync::Arc;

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
use tokio::time::{Duration, timeout};

use crate::{HubApp, dm_history, responder_work::ResponderProtocol};

/// One page asks for the most entries a share page carries.
const PAGE_ENTRIES: u16 = 64;
/// A frame this pull waits for; a silent device is retried from the stored cursor.
const FRAME_TIMEOUT: Duration = Duration::from_secs(60);

/// What one pull did. `retry` means the row stays `getting` for the next trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PullReport {
    pub imported: u32,
    pub state: OutgoingShareState,
    pub retry: bool,
}

/// Pulls `peer_account`'s approved share from its devices, one device at a time.
pub(crate) async fn pull_share(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    peer_account: AccountId,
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
        return Ok(Some(retry_report(&row)));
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
            DeviceResult::Retry(row) => return Ok(Some(retry_report(&row))),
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
        finish_ended(app, &row)
    } else {
        Ok(Some(retry_report(&row)))
    }
}

/// What one friend device answered.
enum DeviceResult {
    Done(OutgoingShare),
    Gone,
    Retry(OutgoingShare),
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
) -> Result<DeviceResult, dm_history::DmHistoryError> {
    // The session's one friendship-history check; every page below keeps the cheap gate.
    if !grant_is_current(app, identity, device, peer_account, grant)? {
        return Ok(DeviceResult::Gone);
    }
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
            return Ok(DeviceResult::Retry(row));
        };
        if !grant_binding_is_current(app, identity, device, peer_account, grant)? {
            return Ok(DeviceResult::Gone);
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
        let frame = match timeout(
            FRAME_TIMEOUT,
            read_frame(
                recv.recv_mut(),
                &[MessageType::DmHistoryShare],
                FRAME_TIMEOUT,
            ),
        )
        .await
        {
            Ok(Ok(frame)) => frame,
            _ => return Ok(DeviceResult::Retry(row)),
        };
        let frame = match frame.decode::<DmHistoryShareFrame>() {
            Ok(frame) => frame,
            Err(hub_net::FrameIoError::Canonical(
                hub_core::codec::CanonicalWireError::Unknown(part),
            )) if !part.is_critical() => continue,
            Err(error) => return Err(error.into()),
        };
        if frame.grant_id != grant.unsigned.grant_id
            || frame.kind != DmHistoryShareKind::PAGE && frame.kind != DmHistoryShareKind::CLOSE
        {
            return Err(dm_history::DmHistoryError::InvalidPage("share frame"));
        }
        match frame.payload()? {
            DmHistorySharePayload::Close(close) => {
                return Ok(match close.code {
                    DmHistoryShareCloseCode::GONE => DeviceResult::Gone,
                    _ => DeviceResult::Retry(row),
                });
            }
            DmHistorySharePayload::Page(page) => {
                let Some(_work) = app
                    .responder_work
                    .admit(ResponderProtocol::DmHistoryShare)
                    .await
                else {
                    return Ok(DeviceResult::Retry(row));
                };
                if !grant_binding_is_current(app, identity, device, peer_account, grant)? {
                    return Ok(DeviceResult::Gone);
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
                    if page.next.is_some() {
                        return Err(dm_history::DmHistoryError::InvalidPage(
                            "done page with a cursor",
                        ));
                    }
                    row.state = OutgoingShareState::Done;
                    if !app.store().commit_dm_history_share_pull(&row)? {
                        return Ok(DeviceResult::Cancelled);
                    }
                    publish(app, identity.account_id(), peer_account);
                    let _ = send.send_mut().finish();
                    return Ok(DeviceResult::Done(row));
                }
                if page.next.is_none() {
                    return Err(dm_history::DmHistoryError::InvalidPage(
                        "page without a cursor or an end",
                    ));
                }
                // Persist the cursor after every applied page; a crash here re-reads a page
                // whose entries dedupe as already here.
                if !app.store().commit_dm_history_share_pull(&row)? {
                    return Ok(DeviceResult::Cancelled);
                }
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
            }
        }
    })
}

/// Whether the stored grant still holds: this account's device signed it, this device asked,
/// the friendship still stands, and the grant started after that friendship and any lifted block.
fn grant_is_current(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    peer_account: AccountId,
    grant: &SignedDmHistoryShareGrant,
) -> Result<bool, dm_history::DmHistoryError> {
    if !grant_binding_is_current(app, identity, device, peer_account, grant)? {
        return Ok(false);
    }
    let unsigned = &grant.unsigned;
    crate::dm_history_share::grant_after_friendship(
        app,
        identity.account_id(),
        peer_account,
        unsigned.issued_at_ms,
    )
    .map_err(|_| dm_history::DmHistoryError::Identity)
}

/// The cheap per-page part of [`grant_is_current`]: the grant's own binding and the current
/// friend gate, without reading the account's friendship history again.
fn grant_binding_is_current(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    peer_account: AccountId,
    grant: &SignedDmHistoryShareGrant,
) -> Result<bool, dm_history::DmHistoryError> {
    let unsigned = &grant.unsigned;
    if unsigned.owner_account_id != peer_account
        || unsigned.requester_account_id != identity.account_id()
        || unsigned.requester_device_id != identity.device_id()
        || unsigned.requester_device_generation != identity.device_generation()
        || unsigned.requester_device_id != device.device_id()
        || unsigned.requester_device_generation != device.generation()
    {
        return Ok(false);
    }
    let manifest = match crate::delivery_retry::recipient_devices::current_manifest(
        app,
        identity.account_id(),
        peer_account,
    ) {
        Ok(manifest) => manifest,
        Err(_) => return Ok(false),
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
        return Ok(false);
    };
    if hub_crypto::verify_dm_history_share_grant_signature(signer.signing_public_key, grant)
        .is_err()
    {
        return Ok(false);
    }
    if !crate::dm_history_share::contact_is_friend(app, identity.account_id(), peer_account)
        .unwrap_or(false)
    {
        return Ok(false);
    }
    Ok(true)
}

fn done_report(row: &OutgoingShare) -> PullReport {
    PullReport {
        imported: row.imported,
        state: OutgoingShareState::Done,
        retry: false,
    }
}

fn retry_report(row: &OutgoingShare) -> PullReport {
    PullReport {
        imported: row.imported,
        state: row.state,
        retry: true,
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
    }))
}

fn publish(app: &HubApp, account_id: AccountId, peer_account_id: AccountId) {
    let _ = app.publish_state_invalidation(
        account_id,
        [crate::StateInvalidationScope::DmHistoryShare { peer_account_id }],
    );
}

/// The app-start and friend-online trigger of every approved pull still `getting`. It waits for
/// a share, route or projection change when nothing is running, and retries an interrupted pull
/// after a short delay.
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
    let mut events = app.subscribe_state_invalidations();
    loop {
        let account = identity.account_id();
        let rows = app
            .store()
            .dm_history_share_getting(account)
            .unwrap_or_default();
        for row in rows {
            // One failing pull never stops the other contacts' pulls.
            let _ = pull_share(
                &app,
                &endpoint,
                identity,
                Arc::clone(&device),
                row.peer_account_id,
            )
            .await;
        }
        let running = app
            .store()
            .dm_history_share_getting(account)
            .is_ok_and(|rows| !rows.is_empty());
        let wait = if running {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(3_600)
        };
        tokio::select! {
            () = cancel.cancelled() => break,
            () = tokio::time::sleep(wait) => {}
            event = events.recv() => {
                let relevant = match event {
                    Ok(event) if event.account_id == account => event.scopes.as_slice().iter().any(|scope| {
                        matches!(
                            scope,
                            crate::StateInvalidationScope::DmHistoryShare { .. }
                                | crate::StateInvalidationScope::DmHistoryPeerReady { .. }
                                | crate::StateInvalidationScope::NetworkRoutes
                                | crate::StateInvalidationScope::AccountProjection
                        )
                    }),
                    Ok(_) => false,
                    // A lagged watcher rescans at once; a closed one stops the trigger.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if relevant {
                    continue;
                }
            }
        }
    }
}

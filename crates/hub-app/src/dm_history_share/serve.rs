//! #182: serving an approved DM-history share over `/hub/dm-history-share/1`.
//!
//! The requester shows the signed grant in `HELLO`; the serving device checks it against its
//! own manifest, the connected endpoint and the friend gate, then answers each `WANT` with the
//! newest-first groups of the conversation. A group is one message, its newest edit and its
//! present reactions. Every failure looks the same: `CLOSE { GONE }`.

use std::{sync::Arc, time::Duration};

use hub_core::{
    bounded::BoundedVec,
    dm_history::DmHistoryEntry,
    dm_history_share::{
        DmHistoryShareAppCursor, DmHistoryShareClose, DmHistoryShareCloseCode,
        DmHistoryShareCursor, DmHistoryShareFrame, DmHistoryShareHello, DmHistoryShareKind,
        DmHistorySharePage, DmHistorySharePayload, DmHistoryShareWant, SignedDmHistoryShareGrant,
    },
    ids::AccountId,
    limits::DM_HISTORY_PAGE_ENTRIES,
    message::MessageType,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{HubConnection, HubProtocolHandler, ProtocolAcceptError, read_frame, write_frame};
use hub_store::{IncomingShare, IncomingShareState, LocalIdentity};
use tokio::time::timeout;

use crate::{HubApp, responder_work::ResponderProtocol};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The idle timeout: a session with no frame for this long ends. A connection also serves at
/// most [`MAX_PAGES_PER_CONNECTION`] pages, as the sibling DM-history session does; the granted
/// range beyond that waits for the requester's next connection.
const FRAME_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_PAGES_PER_CONNECTION: usize = 64;

pub(super) type SessionKey = (AccountId, AccountId, [u8; 16]);

/// One device's reservation of a grant. Dropping it — a closed connection, an idle timeout or a
/// dropped session future — frees the grant on this device.
pub(super) struct SessionGuard<'a> {
    sessions: &'a std::sync::Mutex<std::collections::BTreeSet<SessionKey>>,
    key: SessionKey,
}

impl<'a> SessionGuard<'a> {
    pub(super) fn reserve(
        sessions: &'a std::sync::Mutex<std::collections::BTreeSet<SessionKey>>,
        key: SessionKey,
    ) -> Option<Self> {
        let inserted = sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(key);
        inserted.then_some(Self { sessions, key })
    }
}

impl Drop for SessionGuard<'_> {
    fn drop(&mut self) {
        self.sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.key);
    }
}

pub struct DmHistoryShareHandler {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    /// Test-only: close the connection after this many pages, to exercise a dropped link.
    #[cfg(test)]
    max_pages: Option<usize>,
}

impl DmHistoryShareHandler {
    pub fn new(app: Arc<HubApp>, identity: LocalIdentity, device: Arc<DeviceKeyBundle>) -> Self {
        Self {
            app,
            identity,
            device,
            #[cfg(test)]
            max_pages: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_max_pages(mut self, max_pages: usize) -> Self {
        self.max_pages = Some(max_pages);
        self
    }
}

impl std::fmt::Debug for DmHistoryShareHandler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DmHistoryShareHandler")
            .finish_non_exhaustive()
    }
}

impl HubProtocolHandler for DmHistoryShareHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        serve(
            &self.app,
            self.identity,
            &self.device,
            connection,
            #[cfg(test)]
            self.max_pages,
        )
        .await
        .map_err(ProtocolAcceptError::from_err)
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum DmHistoryShareServeError {
    #[error("DM history share grant is not servable here")]
    Gone,
    #[error("DM history share peer opened no stream in time")]
    Timeout,
    #[error(transparent)]
    Stream(#[from] hub_net::HubStreamError),
    #[error(transparent)]
    Frame(#[from] hub_net::FrameIoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Archive(#[from] hub_store::MessageArchiveStoreError),
    #[error(transparent)]
    History(#[from] crate::message_history::MessageHistoryError),
    #[error(transparent)]
    Authority(#[from] crate::ManifestAuthorityError),
}

/// Runs one serving session. It holds a responder work permit only for the grant and each page's
/// own work, never across a network wait.
async fn serve(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    connection: HubConnection,
    #[cfg(test)] max_pages: Option<usize>,
) -> Result<(), DmHistoryShareServeError> {
    let peer = hub_net::AuthenticatedTransportPeer::from_connection(&connection);
    // One deadline covers the whole handshake, the first stream included (NET-2): a
    // connection that opens nothing, or an optional frame this build skips, never restarts
    // it, so an endpoint cannot hold a handler open frame by frame.
    let deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    let stream = tokio::time::timeout_at(deadline, connection.accept_bi())
        .await
        .map_err(|_| DmHistoryShareServeError::Timeout)??;
    let (mut send, mut recv) = stream.into_parts();
    let hello_frame = loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let raw = read_frame(recv.recv_mut(), &[MessageType::DmHistoryShare], remaining).await?;
        match decode_share_frame(&raw)? {
            DecodedFrame::Known(frame) => break frame,
            DecodedFrame::UnknownEven => continue,
            DecodedFrame::UnknownOdd { grant_id } => {
                return close(&mut send, grant_id, DmHistoryShareCloseCode::UNSUPPORTED).await;
            }
        }
    };
    let DmHistorySharePayload::Hello(hello) = hello_frame.payload()? else {
        return close(
            &mut send,
            hello_frame.grant_id,
            DmHistoryShareCloseCode::GONE,
        )
        .await;
    };
    let hello = *hello;
    if hello_frame.kind != DmHistoryShareKind::HELLO
        || hello.grant.unsigned.grant_id != hello_frame.grant_id
    {
        return close(
            &mut send,
            hello_frame.grant_id,
            DmHistoryShareCloseCode::GONE,
        )
        .await;
    }

    let session_key = (
        identity.account_id(),
        hello.grant.unsigned.requester_account_id,
        hello.grant.unsigned.grant_id,
    );
    // The gate runs before this device reserves anything: a connection that fails it sees GONE,
    // never RETRY_LATER, and an unauthorized caller cannot hold a live grant's slot.
    let Some(work) = app
        .responder_work
        .admit(ResponderProtocol::DmHistoryShare)
        .await
    else {
        return close(
            &mut send,
            hello_frame.grant_id,
            DmHistoryShareCloseCode::RETRY_LATER,
        )
        .await;
    };
    let now = hub_core::time::unix_now_ms().map_err(|_| DmHistoryShareServeError::Gone)?;
    if authorize(
        app,
        identity,
        device,
        peer.endpoint_id(),
        &hello.grant,
        now,
        Gate::Session,
    )
    .is_err()
    {
        return close(
            &mut send,
            hello_frame.grant_id,
            DmHistoryShareCloseCode::GONE,
        )
        .await;
    }
    drop(work);
    let Some(_session) = SessionGuard::reserve(&app.dm_history_share_sessions, session_key) else {
        return close(
            &mut send,
            hello_frame.grant_id,
            DmHistoryShareCloseCode::RETRY_LATER,
        )
        .await;
    };
    let result = run(
        app,
        identity,
        device,
        peer.endpoint_id(),
        &hello,
        now,
        &mut send,
        &mut recv,
        #[cfg(test)]
        max_pages,
    )
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(DmHistoryShareServeError::Gone) => {
            close(
                &mut send,
                hello_frame.grant_id,
                DmHistoryShareCloseCode::GONE,
            )
            .await
        }
        Err(error) => {
            close(
                &mut send,
                hello_frame.grant_id,
                DmHistoryShareCloseCode::GONE,
            )
            .await?;
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    peer_endpoint: hub_core::ids::IrohEndpointId,
    hello: &DmHistoryShareHello,
    now: u64,
    send: &mut hub_net::HubSendStream,
    recv: &mut hub_net::HubRecvStream,
    #[cfg(test)] max_pages: Option<usize>,
) -> Result<(), DmHistoryShareServeError> {
    let grant = &hello.grant;
    begin_serving(app, identity.account_id(), grant, now)?;
    let mut sent_done = false;
    let mut pages_sent = 0_usize;
    // Every exit the loop takes is decided here; the caller performs it after the one place
    // below that marks a finished grant served, so no exit after a done page stays `Serving`.
    enum Exit {
        Finished,
        Close {
            grant_id: [u8; 16],
            code: DmHistoryShareCloseCode,
        },
        Failed(DmHistoryShareServeError),
    }
    let exit = loop {
        let raw = match read_frame(
            recv.recv_mut(),
            &[MessageType::DmHistoryShare],
            FRAME_TIMEOUT,
        )
        .await
        {
            Ok(raw) => raw,
            Err(_) if sent_done => break Exit::Finished,
            Err(error) => break Exit::Failed(error.into()),
        };
        let frame = match decode_share_frame(&raw) {
            Ok(DecodedFrame::Known(frame)) => frame,
            Ok(DecodedFrame::UnknownEven) => continue,
            Ok(DecodedFrame::UnknownOdd { grant_id }) => {
                break Exit::Close {
                    grant_id,
                    code: DmHistoryShareCloseCode::UNSUPPORTED,
                };
            }
            Err(error) => break Exit::Failed(error),
        };
        if frame.grant_id != grant.unsigned.grant_id {
            break Exit::Failed(DmHistoryShareServeError::Gone);
        }
        if sent_done {
            // A WANT after a done page ends the grant: this device served its whole range.
            break Exit::Close {
                grant_id: grant.unsigned.grant_id,
                code: DmHistoryShareCloseCode::GONE,
            };
        }
        let payload = match frame.payload() {
            Ok(payload) => payload,
            Err(hub_core::codec::CanonicalWireError::Unknown(part)) if !part.is_critical() => {
                continue;
            }
            Err(error) => break Exit::Failed(error.into()),
        };
        let DmHistorySharePayload::Want(want) = payload else {
            break Exit::Failed(DmHistoryShareServeError::Gone);
        };
        let Some(work) = app
            .responder_work
            .admit(ResponderProtocol::DmHistoryShare)
            .await
        else {
            break Exit::Close {
                grant_id: grant.unsigned.grant_id,
                code: DmHistoryShareCloseCode::RETRY_LATER,
            };
        };
        // The cheap page gate: the friend gate, the grant's binding and this grant's own
        // `Serving` row. Unfriending, blocking and Stop remove or change that row.
        let now = hub_core::time::unix_now_ms().map_err(|_| DmHistoryShareServeError::Gone)?;
        authorize(app, identity, device, peer_endpoint, grant, now, Gate::Page)?;
        let page = page(app, identity.account_id(), device, grant, &want)?;
        let done = page.done;
        drop(work);
        write_frame_body(
            send,
            &DmHistoryShareFrame::page(grant.unsigned.grant_id, &page)?,
            FRAME_TIMEOUT,
        )
        .await?;
        if done {
            sent_done = true;
        }
        pages_sent = pages_sent.saturating_add(1);
        if !done && pages_sent >= MAX_PAGES_PER_CONNECTION {
            break Exit::Close {
                grant_id: grant.unsigned.grant_id,
                code: DmHistoryShareCloseCode::RETRY_LATER,
            };
        }
        #[cfg(test)]
        {
            if !done && max_pages.is_some_and(|max| pages_sent >= max) {
                // Test-only: drop the link mid-transfer, as a lost connection does, after the
                // page just written reached the requester.
                let _ = send.send_mut().finish();
                let _ = timeout(FRAME_TIMEOUT, send.send_mut().stopped()).await;
                break Exit::Finished;
            }
        }
    };
    if sent_done {
        mark_served(
            app,
            identity.account_id(),
            grant.unsigned.requester_account_id,
            grant.unsigned.grant_id,
        )?;
    }
    match exit {
        Exit::Finished => Ok(()),
        Exit::Close { grant_id, code } => close(send, grant_id, code).await,
        Exit::Failed(error) => Err(error),
    }
}

/// One frame read off the wire: known, an optional frame this build skips, or a later required
/// frame this build must refuse.
enum DecodedFrame {
    Known(DmHistoryShareFrame),
    UnknownEven,
    UnknownOdd { grant_id: [u8; 16] },
}

fn decode_share_frame(
    frame: &hub_net::OwnedFrame,
) -> Result<DecodedFrame, DmHistoryShareServeError> {
    match frame.decode::<DmHistoryShareFrame>() {
        Ok(frame) => Ok(DecodedFrame::Known(frame)),
        Err(hub_net::FrameIoError::Canonical(hub_core::codec::CanonicalWireError::Unknown(
            part,
        ))) => {
            if !part.is_critical() {
                return Ok(DecodedFrame::UnknownEven);
            }
            let grant_id = frame_grant_id(frame.body()).ok_or(DmHistoryShareServeError::Gone)?;
            Ok(DecodedFrame::UnknownOdd { grant_id })
        }
        Err(error) => Err(error.into()),
    }
}

/// The frame header fields this build needs to answer an unknown kind: version, kind and grant
/// id. The rest of the body belongs to the kind this build cannot read.
fn frame_grant_id(body: &[u8]) -> Option<[u8; 16]> {
    let (_, rest) = postcard::take_from_bytes::<hub_core::wire::WireVersion>(body).ok()?;
    let (_, rest) = postcard::take_from_bytes::<DmHistoryShareKind>(rest).ok()?;
    let (grant_id, _) = postcard::take_from_bytes::<[u8; 16]>(rest).ok()?;
    Some(grant_id)
}

/// Which gate a share connection is passing: the session's HELLO, which reads the friendship
/// history once, or one page, which keeps the cheap structural gate and this grant's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    Session,
    Page,
}

/// [`refusal`], logged: every refused grant names its gate and reason (real network rank 38),
/// never an account or a device.
fn authorize(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    peer_endpoint: hub_core::ids::IrohEndpointId,
    grant: &SignedDmHistoryShareGrant,
    now_ms: u64,
    gate: Gate,
) -> Result<(), DmHistoryShareServeError> {
    refusal(app, identity, device, peer_endpoint, grant, now_ms, gate).map_err(|reason| {
        tracing::info!(?gate, reason, "dm history share: answered GONE");
        DmHistoryShareServeError::Gone
    })
}

fn refusal(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    peer_endpoint: hub_core::ids::IrohEndpointId,
    grant: &SignedDmHistoryShareGrant,
    now_ms: u64,
    gate: Gate,
) -> Result<(), &'static str> {
    let unsigned = &grant.unsigned;
    if unsigned.owner_account_id != identity.account_id()
        || unsigned.expires_at_ms <= now_ms
        || device.device_id() != identity.device_id()
        || device.generation() != identity.device_generation()
    {
        return Err("grant binding");
    }
    crate::profile_photo::participants(
        app,
        identity.account_id(),
        identity.iroh_endpoint_id(),
        unsigned.requester_account_id,
        Some(peer_endpoint),
    )
    .map_err(|_| "not a current friend")?;
    let (snapshot, guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(identity.account_id(), unsigned.requester_account_id)
        .map_err(|_| "requester governance unreadable")?;
    if snapshot.is_none() {
        return Err("requester governance missing");
    }
    let requester_manifest = guard
        .current_manifest()
        .ok_or("requester manifest missing")?;
    let Some(connected) = requester_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.iroh_endpoint_id == peer_endpoint)
    else {
        return Err("requester endpoint not in its manifest");
    };
    if connected.device_id != unsigned.requester_device_id
        || connected.device_generation != unsigned.requester_device_generation
    {
        return Err("requester device is not the grant's");
    }
    let own = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| "own manifest unreadable")?;
    let Some(signer) = own
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.signer_device_id
                && entry.device_generation == unsigned.signer_device_generation
        })
    else {
        return Err("grant signer not in own manifest");
    };
    hub_crypto::verify_dm_history_share_grant_signature(signer.signing_public_key, grant)
        .map_err(|_| "grant signature")?;
    let row = app
        .store()
        .dm_history_share_incoming(identity.account_id(), unsigned.requester_account_id)
        .map_err(|_| "share row unreadable")?;
    match gate {
        Gate::Session => {
            // This device's own live approval of the grant: unfriending or blocking deletes the
            // row, so the friendship stood since the grant was signed, and a re-sync acceptance
            // after it (a restored device's relink) does not void it (real network rank 38).
            let approved_here = row
                .as_ref()
                .is_some_and(|row| live_approval_of(row, unsigned.grant_id));
            if !approved_here
                && !super::grant_after_friendship(
                    app,
                    identity.account_id(),
                    unsigned.requester_account_id,
                    unsigned.issued_at_ms,
                )
                .unwrap_or(false)
            {
                return Err(if row.is_some() {
                    "grant predates the friendship, no live approval row"
                } else {
                    "grant predates the friendship, no share row"
                });
            }
            if let Some(row) = row {
                if row.request_id != unsigned.grant_id && row.received_at_ms > unsigned.issued_at_ms
                {
                    return Err("a newer request replaced the grant's row");
                }
                if row.request_id == unsigned.grant_id
                    && matches!(
                        row.state,
                        IncomingShareState::Declined
                            | IncomingShareState::Stopped
                            | IncomingShareState::Served
                    )
                {
                    return Err("the grant's row is declined, stopped or served");
                }
            }
        }
        Gate::Page => {
            let Some(row) = row else {
                return Err("page: share row gone");
            };
            if row.request_id != unsigned.grant_id || row.state != IncomingShareState::Serving {
                return Err("page: share row is not this grant serving");
            }
        }
    }
    Ok(())
}

/// Whether `row` is this device's live approval of the grant `grant_id`: approved, or already
/// serving it.
fn live_approval_of(row: &IncomingShare, grant_id: [u8; 16]) -> bool {
    row.request_id == grant_id
        && matches!(
            row.state,
            IncomingShareState::Approved | IncomingShareState::Serving
        )
}

/// Adopts the row as this grant's once `authorize` passed, in one write whose own check keeps a
/// stop or decline that arrived meanwhile.
fn begin_serving(
    app: &HubApp,
    account_id: AccountId,
    grant: &SignedDmHistoryShareGrant,
    now_ms: u64,
) -> Result<(), DmHistoryShareServeError> {
    app.store()
        .begin_dm_history_share_serving(account_id, grant, now_ms)?;
    Ok(())
}

/// Marks the grant served from its own `Serving` row in one write; a sibling decision or stop
/// that arrived meanwhile stays.
fn mark_served(
    app: &HubApp,
    account_id: AccountId,
    peer_account_id: AccountId,
    grant_id: [u8; 16],
) -> Result<(), DmHistoryShareServeError> {
    app.store()
        .mark_dm_history_share_served(account_id, peer_account_id, grant_id)?;
    Ok(())
}

/// Whether `entries` still fit one share page with a cursor inside an app.
fn page_fits(entries: &[DmHistoryEntry]) -> bool {
    let page = DmHistorySharePage {
        entries: match BoundedVec::new(entries.to_vec()) {
            Ok(entries) => entries,
            Err(_) => return false,
        },
        next: Some(DmHistoryShareCursor {
            created_at_ms: u64::MAX,
            seq: u64::MAX,
            app: Some(DmHistoryShareAppCursor {
                instance: [0xff; 16],
                after_serial: u64::MAX,
            }),
        }),
        done: false,
        ext: Default::default(),
    };
    hub_core::codec::encode_canonical_body(&page)
        .is_ok_and(|bytes| bytes.len() <= hub_core::limits::DM_HISTORY_SHARE_PAYLOAD_BYTES)
}

/// Yapps lane 2: one page of the updates of the app `at` names, oldest first, each with its
/// original author, then the cursor to go on from: further into the app while updates
/// remain, else past it to the next older message. An app that is not this conversation's
/// ends at once.
fn app_page(
    app: &HubApp,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    requester: AccountId,
    after: DmHistoryShareCursor,
    at: DmHistoryShareAppCursor,
    max_entries: usize,
) -> Result<DmHistorySharePage, DmHistoryShareServeError> {
    let webxdc = app.store().webxdc_state();
    let finished = DmHistoryShareCursor { app: None, ..after };
    let in_conversation = webxdc
        .instance(account_id, &at.instance)
        .ok()
        .flatten()
        .is_some_and(|record| record.dm_peer() == Some(requester));
    let mut entries: Vec<DmHistoryEntry> = Vec::new();
    let mut last = at.after_serial;
    let mut more = false;
    if in_conversation {
        let key = hub_crypto::WebxdcStorageKey::for_device(device);
        let limit = max_entries.min(hub_core::webxdc::WEBXDC_UPDATE_PAGE);
        let updates = webxdc
            .updates(&key, account_id, &at.instance, at.after_serial, limit)
            .map_err(|_| DmHistoryShareServeError::Gone)?;
        more = updates.len() == limit;
        for update in updates {
            let body = hub_core::webxdc::DirectMessageAppUpdate {
                version: hub_core::wire::WireVersion::new(),
                instance: at.instance,
                serial: update.author_serial,
                payload: hub_core::bounded::BoundedBytes::new(update.payload)
                    .map_err(|_| DmHistoryShareServeError::Gone)?,
                summary: hub_core::bounded::BoundedString::new(update.summary)
                    .map_err(|_| DmHistoryShareServeError::Gone)?,
                seen: BoundedVec::new(update.seen).map_err(|_| DmHistoryShareServeError::Gone)?,
                ext: hub_core::webxdc::WebxdcUpdateExtensions {
                    checkpoint: (update.checkpoint != 0).then_some(update.checkpoint),
                    ..Default::default()
                },
            };
            let entry = DmHistoryEntry::encode(
                u64::try_from(entries.len() + 1).map_err(|_| DmHistoryShareServeError::Gone)?,
                requester,
                &hub_core::dm_history::DecodedDmHistoryEntry::AppUpdate(
                    hub_core::dm_history::DmHistoryAppUpdate::new(
                        update.author_account,
                        update.author_device,
                        update.signed_at_ms,
                        &body,
                    )
                    .map_err(|_| DmHistoryShareServeError::Gone)?,
                ),
            )
            .map_err(|_| DmHistoryShareServeError::Gone)?;
            entries.push(entry);
            if !page_fits(&entries) && entries.len() > 1 {
                entries.pop();
                more = true;
                break;
            }
            last = update.local_serial;
        }
    }
    let next = if more && last > at.after_serial {
        DmHistoryShareCursor {
            app: Some(DmHistoryShareAppCursor {
                instance: at.instance,
                after_serial: last,
            }),
            ..after
        }
    } else {
        finished
    };
    Ok(DmHistorySharePage {
        entries: BoundedVec::new(entries).map_err(|_| DmHistoryShareServeError::Gone)?,
        next: Some(next),
        done: false,
        ext: Default::default(),
    })
}

pub(super) fn page(
    app: &HubApp,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    grant: &SignedDmHistoryShareGrant,
    want: &DmHistoryShareWant,
) -> Result<DmHistorySharePage, DmHistoryShareServeError> {
    want.validate_shape()
        .map_err(|_| DmHistoryShareServeError::Gone)?;
    let unsigned = &grant.unsigned;
    let max_entries = usize::from(want.max_entries).min(DM_HISTORY_PAGE_ENTRIES);
    // Yapps lane 2: inside an app's updates, page them before any older message.
    if let Some(after) = want.after
        && let Some(at) = after.app
    {
        return app_page(
            app,
            account_id,
            device,
            unsigned.requester_account_id,
            after,
            at,
            max_entries,
        );
    }
    // Every message contributes at least its own entry, so reading a page's worth of messages
    // is enough to fill the entry cap; groups stay whole below.
    let read = app.store().message_archive().timeline_history_entries(
        account_id,
        unsigned.requester_account_id,
        unsigned.since_ms,
        unsigned.until_ms,
        want.after.map(|cursor| hub_store::MessageArchiveCursor {
            created_at_ms: cursor.created_at_ms,
            archive_seq: cursor.seq,
        }),
        DM_HISTORY_PAGE_ENTRIES,
    )?;
    let mut groups: Vec<Vec<hub_store::MessageArchiveHistoryEntry>> = Vec::new();
    for entry in read.entries {
        let same_group = groups.last().is_some_and(|group| {
            group
                .first()
                .is_some_and(|first| first.history_seq() == entry.history_seq())
        });
        if same_group {
            if let Some(group) = groups.last_mut() {
                group.push(entry);
            }
        } else {
            groups.push(vec![entry]);
        }
    }
    let group_count = groups.len();
    let mut selected: Vec<DmHistoryEntry> = Vec::new();
    let mut next = None;
    let mut selected_groups = 0;
    let mut app_pending = false;
    for group in groups {
        let mut group_entries = Vec::new();
        let mut group_cursor = None;
        for entry in &group {
            if let hub_store::MessageArchiveHistoryEntry::Message { message, .. } = entry {
                // Yapps lane 2: an app's message is followed by its app's updates.
                let instance = app
                    .store()
                    .webxdc_state()
                    .instance_for_message(account_id, message.delivery_id())
                    .ok()
                    .flatten();
                group_cursor = Some(DmHistoryShareCursor {
                    created_at_ms: message.created_at_ms(),
                    seq: message.archive_seq(),
                    app: instance.map(|instance| DmHistoryShareAppCursor {
                        instance,
                        after_serial: 0,
                    }),
                });
            }
            let Ok(encoded) = app.message_history().history_entry(device, entry) else {
                // A row this device cannot open is skipped; the rest of the page goes on.
                continue;
            };
            group_entries.push(encoded);
        }
        let exceeds_entries = selected.len() + group_entries.len() > max_entries;
        if exceeds_entries && !selected.is_empty() {
            break;
        }
        let mut trial = selected.clone();
        trial.extend_from_slice(&group_entries);
        let trial_next = group_cursor.or(next);
        let page = DmHistorySharePage {
            entries: BoundedVec::new(trial).map_err(|_| DmHistoryShareServeError::Gone)?,
            next: trial_next,
            done: false,
            ext: Default::default(),
        };
        let too_large = hub_core::codec::encode_canonical_body(&page)
            .map(|bytes| bytes.len() > hub_core::limits::DM_HISTORY_SHARE_PAYLOAD_BYTES)
            .unwrap_or(true);
        if too_large && !selected.is_empty() {
            break;
        }
        selected.extend(group_entries);
        next = group_cursor.or(next);
        selected_groups += 1;
        // The page ends after an app's message, so the next page starts its updates.
        if group_cursor.is_some_and(|cursor| cursor.app.is_some()) {
            app_pending = true;
            break;
        }
    }
    for (index, entry) in selected.iter_mut().enumerate() {
        entry.seq = u64::try_from(index + 1).map_err(|_| DmHistoryShareServeError::Gone)?;
    }
    // Only an exhausted range whose every read group made it onto this page is done.
    let done = read.exhausted && selected_groups == group_count && !app_pending;
    Ok(DmHistorySharePage {
        entries: BoundedVec::new(selected).map_err(|_| DmHistoryShareServeError::Gone)?,
        next: if done { None } else { next },
        done,
        ext: Default::default(),
    })
}

async fn close(
    send: &mut hub_net::HubSendStream,
    grant_id: [u8; 16],
    code: DmHistoryShareCloseCode,
) -> Result<(), DmHistoryShareServeError> {
    let frame = DmHistoryShareFrame::close(
        grant_id,
        &DmHistoryShareClose {
            code,
            ext: Default::default(),
        },
    )?;
    write_frame_body(send, &frame, FRAME_TIMEOUT).await?;
    let _ = send.send_mut().finish();
    // The close frame must reach the requester before the connection goes away.
    let _ = timeout(FRAME_TIMEOUT, send.send_mut().stopped()).await;
    Ok(())
}

async fn write_frame_body(
    send: &mut hub_net::HubSendStream,
    frame: &DmHistoryShareFrame,
    deadline: Duration,
) -> Result<(), DmHistoryShareServeError> {
    let body = hub_core::codec::encode_canonical_body(frame)?;
    write_frame(
        send.send_mut(),
        MessageType::DmHistoryShare,
        &body,
        deadline,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod live_approval_tests {
    use super::*;

    /// Real network rank 38: only this grant's own approval, still approved or serving, stands
    /// in for the friendship check; a decided-against, stopped, served or other request's row
    /// does not.
    #[test]
    fn only_this_grants_live_approval_counts() {
        let row = |request_id: [u8; 16], state| IncomingShare {
            account_id: AccountId::from_bytes([1; 32]),
            peer_account_id: AccountId::from_bytes([2; 32]),
            request_id,
            days: 0,
            requester_device_id: hub_core::ids::DeviceId::from_bytes([3; 32]),
            requester_device_generation: 1,
            received_at_ms: 1_000,
            state,
            decided_at_ms: Some(1_100),
            grant_expires_at_ms: Some(9_000),
        };
        for state in [IncomingShareState::Approved, IncomingShareState::Serving] {
            assert!(live_approval_of(&row([7; 16], state), [7; 16]));
            assert!(!live_approval_of(&row([8; 16], state), [7; 16]));
        }
        for state in [
            IncomingShareState::Pending,
            IncomingShareState::Declined,
            IncomingShareState::Served,
            IncomingShareState::Stopped,
        ] {
            assert!(!live_approval_of(&row([7; 16], state), [7; 16]));
        }
    }
}

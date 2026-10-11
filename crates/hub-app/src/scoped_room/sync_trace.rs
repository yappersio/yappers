//! Swarm-only, bounded opt-in sync metadata. No bodies, ciphertext or state transitions.
use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId, RoomChannelId, RoomId},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
};

use crate::swarm_hooks::{sync_trace_allowed, sync_trace_enabled, sync_trace_hex as hex};

#[derive(Clone, Copy)]
pub(super) struct Context {
    pub(super) room: RoomId,
    pub(super) local_device: DeviceId,
    pub(super) peer: AccountId,
    pub(super) endpoint: IrohEndpointId,
    pub(super) queue: u64,
}

pub(super) struct Metadata {
    channel: Option<RoomChannelId>,
    kind: &'static str,
    detail: String,
}

fn operation_metadata(operation: &SignedRoomScopedOperation) -> String {
    let body = &operation.unsigned.id_body;
    format!(
        "op={} channel={:?} author={} device={} generation={} manifest={} seq={} created_ms={} kind={:?} previous={:?} parents={:?}",
        hex(operation.unsigned.operation_id.as_bytes()),
        body.scope.channel_id.map(|id| hex(id.as_bytes())),
        hex(body.author_account_id.as_bytes()),
        hex(body.author_device_id.as_bytes()),
        body.author_device_generation,
        hex(body.author_manifest_id.as_bytes()),
        body.author_seq,
        body.created_at_ms,
        body.operation_kind,
        body.previous_operation_id.map(|id| hex(id.as_bytes())),
        body.causal_parents
            .as_slice()
            .iter()
            .map(|id| hex(id.as_bytes()))
            .collect::<Vec<_>>(),
    )
}

pub(super) fn metadata(frame: &RoomScopedFrame) -> Option<Metadata> {
    if !sync_trace_enabled() {
        return None;
    }
    let (channel, kind, detail) = match &frame.kind {
        RoomScopedFrameKind::OpsPush { ops, .. } => (
            ops.as_slice()
                .first()
                .and_then(|op| op.unsigned.id_body.scope.channel_id),
            "OpsPush",
            format!(
                "{:?}",
                ops.as_slice()
                    .iter()
                    .map(operation_metadata)
                    .collect::<Vec<_>>()
            ),
        ),
        RoomScopedFrameKind::GossipPush { entries, .. } => (
            entries
                .as_slice()
                .first()
                .and_then(|entry| entry.operation.unsigned.id_body.scope.channel_id),
            "GossipPush",
            format!(
                "{:?}",
                entries
                    .as_slice()
                    .iter()
                    .map(|entry| operation_metadata(&entry.operation))
                    .collect::<Vec<_>>()
            ),
        ),
        RoomScopedFrameKind::WantOps { operation_ids } => (
            None,
            "WantOps",
            format!(
                "{:?}",
                operation_ids
                    .as_slice()
                    .iter()
                    .map(|id| hex(id.as_bytes()))
                    .collect::<Vec<_>>()
            ),
        ),
        RoomScopedFrameKind::HistoryPull(pull) => (
            None,
            "HistoryPull",
            format!(
                "topic={} since={} before={:?} max_ops={} nonce={:?}",
                hex(pull.topic.as_bytes()),
                pull.since_ms,
                pull.before.map(|(seq, id)| (seq, hex(id.as_bytes()))),
                pull.max_ops,
                pull.ext.request_nonce
            ),
        ),
        RoomScopedFrameKind::HistoryPage(page) => (
            page.operations
                .as_slice()
                .first()
                .and_then(|op| op.unsigned.id_body.scope.channel_id),
            "HistoryPage",
            format!(
                "topic={} next={:?} floors={:?} nonce={:?} operations={:?}",
                hex(page.topic.as_bytes()),
                page.next.map(|(seq, id)| (seq, hex(id.as_bytes()))),
                page.floors,
                page.ext.request_nonce,
                page.operations
                    .as_slice()
                    .iter()
                    .map(operation_metadata)
                    .collect::<Vec<_>>()
            ),
        ),
        RoomScopedFrameKind::Heads {
            scope, heads, page, ..
        } => (
            scope.channel_id,
            "Heads",
            format!(
                "scope={:?} page={} heads={:?}",
                scope,
                page,
                heads
                    .as_slice()
                    .iter()
                    .map(|id| hex(id.as_bytes()))
                    .collect::<Vec<_>>()
            ),
        ),
        RoomScopedFrameKind::HeadsDigest {
            topic,
            digest,
            request,
        } => (
            None,
            "HeadsDigest",
            format!(
                "topic={} digest={:?} request={}",
                hex(topic.as_bytes()),
                digest,
                request
            ),
        ),
        RoomScopedFrameKind::AuthorityRequest { account_id, nonce } => (
            None,
            "AuthorityRequest",
            format!("account={} nonce={:?}", hex(account_id.as_bytes()), nonce),
        ),
        RoomScopedFrameKind::AuthorityResponsePage {
            account_id,
            nonce,
            page,
        } => (
            None,
            "AuthorityResponsePage",
            format!(
                "account={} nonce={:?} page={} last={}",
                hex(account_id.as_bytes()),
                nonce,
                page.page_index,
                page.last
            ),
        ),
        RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce } => (
            None,
            "AuthorityUnavailable",
            format!("account={} nonce={:?}", hex(account_id.as_bytes()), nonce),
        ),
        _ => return None,
    };
    Some(Metadata {
        channel,
        kind,
        detail,
    })
}

pub(super) fn frame(
    context: Context,
    stage: &'static str,
    metadata: &Metadata,
    outcome: &impl std::fmt::Debug,
) {
    if sync_trace_allowed(Some(context.room), metadata.channel) {
        tracing::debug!(target: "hub_sync_trace", stage, room = %hex(context.room.as_bytes()), channel = ?metadata.channel.map(|id| hex(id.as_bytes())), local_device = %hex(context.local_device.as_bytes()), peer = %hex(context.peer.as_bytes()), endpoint = %hex(context.endpoint.as_bytes()), queue = context.queue, kind = metadata.kind, detail = %metadata.detail, ?outcome);
    }
}

pub(super) fn state(
    room: Option<RoomId>,
    channel: Option<RoomChannelId>,
    stage: &'static str,
    detail: &impl std::fmt::Debug,
) {
    if sync_trace_allowed(room, channel) {
        tracing::debug!(target: "hub_sync_trace", stage, room = ?room.map(|id| hex(id.as_bytes())), channel = ?channel.map(|id| hex(id.as_bytes())), ?detail);
    }
}

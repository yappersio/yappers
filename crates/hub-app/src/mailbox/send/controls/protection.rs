//! Exact delivered packets keep their bounded soft work after the live outbox releases them.
use super::*;

pub(super) fn read(
    store: &hub_store::Store,
    key: SendKey,
    now_ms: u64,
) -> Result<Option<hub_core::packet::PacketEnvelope>, MailboxError> {
    use hub_core::codec::decode_canonical_body;
    let intent = store
        .mailbox()
        .load_send(key)?
        .ok_or(MailboxError::NotFound)?;
    if now_ms >= hub_store::mailbox::send_intent::send_deadline(&intent.row) {
        let next = super::super::expire(&intent.row, now_ms)?;
        store
            .mailbox()
            .transition_send(key, intent.row.generation, &next)?;
        return Ok(None);
    }
    let packet = match intent.artifact {
        Some(bytes) => decode_canonical_body(&bytes)?,
        None => {
            let inner: hub_core::mailbox::copy::Inner =
                decode_canonical_body(intent.inner.as_deref().ok_or(MailboxError::NotFound)?)?;
            decode_canonical_body(inner.artifact.as_slice())?
        }
    };
    let packet: hub_core::packet::PacketEnvelope = packet;
    if key.account != packet.from_account
        || key.logical_id != packet.delivery_id
        || key.revision != packet.delivery_revision
    {
        return Err(MailboxError::ImmutableConflict);
    }
    Ok(Some(packet))
}

pub(super) async fn resume(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    device: Arc<DeviceKeyBundle>,
    packet: &hub_core::packet::PacketEnvelope,
    now: u64,
    until: tokio::time::Instant,
) -> std::time::Duration {
    let result = tokio::time::timeout_at(
        until,
        Box::pin(
            app.delivery_retry()
                .retry_delivered_packet_copy(endpoint, device, packet, now),
        ),
    )
    .await;
    let delay = match result {
        Ok(Ok(())) => 5,
        Ok(Err(crate::DeliveryRetryError::MailboxMaterialize(error)))
            if matches!(
                error.as_ref(),
                super::super::materialize::MaterializeError::Repository(
                    MailboxError::PendingAuthority
                )
            ) =>
        {
            // A capability follow-up can reach our mailbox after its live decision.
            if app
                .mailbox_foreground
                .load(std::sync::atomic::Ordering::Acquire)
            {
                app.wake_mailbox_receive(
                    packet.from_account,
                    crate::MailboxPollTrigger::ConfigurationChanged,
                );
            }
            30
        }
        failed => {
            tracing::debug!(?failed, "delivered packet protection remains pending");
            30
        }
    };
    std::time::Duration::from_secs(delay)
}

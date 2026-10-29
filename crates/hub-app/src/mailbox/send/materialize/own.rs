//! Own-history materialization reuses the sealed artifact staged by the source history writer.
use super::*;
use hub_core::{codec::decode_canonical_body, mailbox::copy::InnerKind};

/// Derives current own destinations and freezes complete Inner before its first Put.
/// Repeated calls return existing exact bytes; missing authority leaves source work pending.
pub fn own_history(
    store: &hub_store::Store,
    device: &DeviceKeyBundle,
    key: SendKey,
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<Ed25519PublicKey>,
    now_ms: u64,
) -> Result<SendKey, MaterializeError> {
    if key.kind != InnerKind::OWN_HISTORY {
        return Err(MailboxError::InvalidInput("own materialization kind").into());
    }
    store.mailbox().check_current_device(key.account, device)?;
    let mut intent = store
        .mailbox()
        .load_send(key)?
        .ok_or(MailboxError::NotFound)?;
    if intent.row.peer != key.account {
        return Err(MailboxError::ImmutableConflict.into());
    }
    if intent.row.inner_hash.is_some() {
        return Ok(key);
    }
    let artifact = intent
        .artifact
        .as_deref()
        .ok_or(MailboxError::PendingAuthority)?;
    let packet: PacketEnvelope = decode_canonical_body(artifact)?;
    if packet.from_account != key.account
        || packet.to_account != key.account
        || packet.from_device != device.device_id()
        || packet.from_device_generation != device.generation()
        || intent.row.artifact_hash != *blake3::hash(artifact).as_bytes()
    {
        return Err(MailboxError::ImmutableConflict.into());
    }
    if intent.row.destinations.is_empty() {
        intent.row = store
            .mailbox()
            .prepare_own_send(device, key, intent.row.generation)?;
    }
    let authority = evidence(store, device, &packet, artifact, pins)?;
    let frozen = materialize_send(&intent.row, artifact, Some(authority), now_ms, Wake::NONE)?;
    store.mailbox().check_current_device(key.account, device)?;
    store
        .mailbox()
        .freeze_send(key, intent.row.generation, &frozen)?;
    Ok(key)
}

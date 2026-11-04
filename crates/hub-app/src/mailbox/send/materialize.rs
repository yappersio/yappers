//! Ordinary packets reuse complete locally confirmed authority publications.
//! This blocking adapter signs and freezes Inner once; it never dials, publishes
//! records, extends retirement or creates another packet/transport identity.
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{authority::OfflineAuthority, copy::Wake, records::RecordKind},
    packet::PacketEnvelope,
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{
    MailboxError,
    send_intent::{SendKey, materialize_send},
};
mod own;
pub use own::own_history;

/// Materialization failures retain the outbox artifact and original compact intent.
#[derive(Debug, thiserror::Error)]
pub enum MaterializeError {
    /// Current own/control/ticket source is absent, unsupported or changed.
    #[error(transparent)]
    Repository(#[from] MailboxError),
    /// Original canonical artifact or authority shape is unsupported or malformed.
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    /// Device certificate or exact artifact binding did not verify.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
}
/// Freezes the exact already sealed outbox packet after every own authority
/// source has a bound complete publication result. Run in the existing bounded
/// worker lane; missing evidence leaves live delivery usable and mailbox pending.
/// Repeated calls return the original frozen bytes without signing or publishing.
pub fn packet(
    store: &hub_store::Store,
    device: &DeviceKeyBundle,
    packet: &PacketEnvelope,
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<Ed25519PublicKey>,
    corrected_now_ms: u64,
    wake: Wake,
) -> Result<SendKey, MaterializeError> {
    let key = SendKey {
        account: packet.from_account,
        logical_id: packet.delivery_id,
        revision: packet.delivery_revision,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    };
    store.mailbox().check_current_device(key.account, device)?;
    if packet.from_device != device.device_id()
        || packet.from_device_generation != device.generation()
    {
        return Err(MailboxError::StateChanged.into());
    }
    let artifact = encode_canonical_body(packet)?;
    let mut intent = store
        .mailbox()
        .load_send(key)?
        .ok_or(MailboxError::NotFound)?;
    if intent.row.artifact_hash != *blake3::hash(&artifact).as_bytes() {
        return Err(MailboxError::ImmutableConflict.into());
    }
    if intent.row.inner_hash.is_some() {
        super::epochs::refresh(store, key, corrected_now_ms)?;
        return Ok(key);
    }
    if let Some(ticket) = store.mailbox().load_ticket(key.account, intent.row.peer)? {
        intent.row = store
            .mailbox()
            .retarget_unsaved_send(key, &ticket, corrected_now_ms)?;
    }
    if intent.row.destinations.is_empty() {
        if store
            .mailbox()
            .load_ticket(key.account, intent.row.peer)?
            .is_none()
            && let Some(received) = store
                .mailbox()
                .recovered_peer_ticket(key.account, intent.row.peer)?
        {
            let latest = store
                .mailbox()
                .load_control_authority(key.account, intent.row.peer)?
                .ok_or(MailboxError::PendingAuthority)?;
            let ticket =
                store
                    .mailbox()
                    .prepare_recovered_ticket(key.account, &received, &latest, &pins)?;
            store.mailbox().install_ticket(ticket)?;
        }
        let ticket = store
            .mailbox()
            .load_ticket(key.account, intent.row.peer)?
            .ok_or(MailboxError::PendingAuthority)?;
        intent.row = store
            .mailbox()
            .prepare_send(key, intent.row.generation, &ticket.stores()?)?;
    }
    let authority = evidence(store, device, packet, &artifact, pins)?;
    let frozen = materialize_send(
        &intent.row,
        &artifact,
        Some(authority),
        corrected_now_ms,
        wake,
    )?;
    store.mailbox().check_current_device(key.account, device)?;
    store
        .mailbox()
        .freeze_send(key, intent.row.generation, &frozen)?;
    Ok(key)
}

fn evidence(
    store: &hub_store::Store,
    device: &DeviceKeyBundle,
    packet: &PacketEnvelope,
    artifact: &[u8],
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<Ed25519PublicKey>,
) -> Result<CanonicalBytes<OfflineAuthority, 3896>, MaterializeError> {
    let mut authority = authority_template(
        store,
        device,
        packet.from_account,
        packet.sender_manifest_id,
        pins,
    )?;
    authority.artifact_hash = *blake3::hash(artifact).as_bytes();
    Ok(CanonicalBytes::from_value(
        &device.sign_mailbox_offline_authority(packet.from_account, authority, artifact)?,
    )?)
}

pub(crate) fn authority_template(
    store: &hub_store::Store,
    device: &DeviceKeyBundle,
    account: hub_core::ids::AccountId,
    manifest_id: hub_core::ids::ManifestId,
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<Ed25519PublicKey>,
) -> Result<OfflineAuthority, MaterializeError> {
    store.mailbox().check_current_device(account, device)?;
    let locator = store
        .mailbox()
        .confirmed_authority_locator(account, manifest_id)?;
    let certificate = store
        .mailbox()
        .preferred_device_certificate(account, device.device_id())?
        .ok_or(MailboxError::PendingAuthority)?;
    let certified = certificate.decode()?;
    let activation = if certified.pending {
        let rule = hub_core::mailbox::provisioning::ActivationRule {
            account,
            device: certified.device_id,
            generation: certified.device_generation,
            signing_key: certified.signing_key,
            authorization_id: certified.authorization_id,
            ext: Default::default(),
        };
        Some(
            store
                .mailbox()
                .accepted_device_activation(account, &rule)?
                .ok_or(MailboxError::PendingAuthority)?,
        )
    } else {
        None
    };
    for exact in locator.routes.as_slice() {
        let route = exact.decode()?;
        let introduction = route.store.decode()?;
        let service = introduction.store_id;
        let pin = pins(service).ok_or(MailboxError::PendingAuthority)?;
        if introduction.service_key != pin.into_bytes() {
            return Err(MailboxError::StateChanged.into());
        }
        let job = hub_store::mailbox::restore::publication_job(
            account,
            device.device_id(),
            device.generation(),
            service,
            hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
        );
        let publication = store
            .mailbox()
            .publication_for_record(account, job, route.record_id)?
            .ok_or(MailboxError::PendingAuthority)?;
        let head = publication.head().decode()?;
        if !publication.published()
            || publication.store() != service
            || head.kind != RecordKind::ACCOUNT_AUTHORITY
            || head.record_id != route.record_id
            || publication.snapshot_revision() != Some(locator.revision)
            || publication.seal_key() != Some(locator.seal_key)
            || head.plaintext_hash != locator.plaintext_hash
        {
            return Err(MailboxError::PendingAuthority.into());
        }
    }
    Ok(OfflineAuthority {
        certificate,
        account: CanonicalBytes::from_value(&locator)?,
        activation,
        artifact_hash: [0; 32],
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
}

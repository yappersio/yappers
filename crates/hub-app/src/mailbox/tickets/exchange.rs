//! Acceptance prepares one root-free signed ticket control for the same decision writer.
//! Its complete artifact survives restart; transport waits for the decision's positive evidence.
use super::*;
use hub_store::mailbox::{MailboxError, send_intent::CompactSend};

pub(crate) fn stage_exchange_draft(
    app: &crate::HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    now_ms: u64,
    entropy: &mut impl hub_crypto::EntropySource,
) -> Result<CompactSend, TicketIssueError> {
    let catalog = app.mailbox_catalog()?;
    prepare_reply_grants(true, app.store(), account, peer, device, |store| {
        catalog.pin(store).map(|pin| pin.service_key())
    })?;
    let certificate = app
        .store()
        .mailbox()
        .preferred_device_certificate(account, device.device_id())?
        .ok_or(MailboxError::PendingAuthority)?
        .decode()?;
    let mut logical = [0; 16];
    let mut seed = [0; 32];
    entropy
        .fill(&mut logical)
        .map_err(hub_store::mailbox::MailboxError::from)?;
    entropy
        .fill(&mut seed)
        .map_err(hub_store::mailbox::MailboxError::from)?;
    let exchange = compose_exchange(
        app.store(),
        account,
        peer,
        DeliveryId::from_bytes(logical),
        device,
        &certificate,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )?;
    Ok(CompactSend::ticket_exchange(&exchange, now_ms, seed)?)
}

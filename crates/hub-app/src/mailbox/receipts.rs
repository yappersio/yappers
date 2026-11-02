//! Explicit receipt opportunities reuse current soft send intents and never create feedback.

mod replay;
pub use replay::{ReceiptReplayCoordinator, ReceiptReplayIssue, ReceiptReplayReport};

use hub_core::{
    ids::AccountId,
    mailbox::storage_types::client_receive::{ClientReceiptIntent, ReceiptIntentState},
};
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{MailboxError, MailboxResult, MailboxScanCursor};

pub(super) fn receipt_delay() -> Result<u64, hub_crypto::EntropyError> {
    use hub_crypto::EntropySource;
    let mut random = [0; 4];
    hub_crypto::OsEntropy.fill(&mut random)?;
    Ok(5000 + u64::from(u32::from_le_bytes(random) % 25001))
}

/// Disposable account-bound scan position for explicitly triggered receipt work.
/// Each call examines at most 64 rows; settled/unsupported prefixes cannot starve later work.
pub struct ReceiptCoordinator {
    account: AccountId,
    after: Option<MailboxScanCursor>,
    next_at: Option<u64>,
}
impl ReceiptCoordinator {
    /// Creates an account's receipt worker state without starting a timer or runtime.
    pub const fn new(account: AccountId) -> Self {
        Self {
            account,
            after: None,
            next_at: None,
        }
    }
    /// Freezes one due batch with the same verified authority used by ordinary packets.
    /// Missing authority leaves every receipt owed for a later account opportunity.
    pub(crate) fn stage(
        &mut self,
        store: &hub_store::Store,
        device: &DeviceKeyBundle,
        catalog: &hub_net::mailbox_catalog::MailboxCatalog,
        now: u64,
    ) -> Result<Option<u64>, super::send::materialize::MaterializeError> {
        let delay = receipt_delay().map_err(MailboxError::from)?;
        let read_more = store
            .mailbox()
            .stage_read_receipts(self.account, device, now, delay)?;
        let rows = self.due(store, device, now)?;
        if rows.is_empty() {
            return Ok((read_more || self.after.is_some())
                .then_some(now)
                .or(self.next_at));
        }
        let authority = store
            .mailbox()
            .load_control_authority(self.account, self.account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let manifest = authority
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        let template = super::send::materialize::authority_template(
            store,
            device,
            self.account,
            manifest.manifest_id,
            |service| catalog.pin(service).map(|pin| pin.service_key()),
        )?;
        let prepared = store.mailbox().prepare_receipt_batch(
            device,
            &rows,
            template,
            now,
            &mut hub_crypto::OsEntropy,
        )?;
        store.mailbox().freeze_receipt_batch(prepared)?;
        Ok(Some(now))
    }
    /// Builds at most one due recipient batch from one bounded page. Disk/signing
    /// belongs in the account's existing blocking lane. The resulting frozen intent
    /// is P-only soft work driven by the same sender as other mailbox intents.
    pub(crate) fn due(
        &mut self,
        store: &hub_store::Store,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> MailboxResult<Vec<ClientReceiptIntent>> {
        let repo = store.mailbox();
        if !repo.receipt_emission_enabled(self.account)? {
            self.next_at = None;
            return Ok(Vec::new());
        }
        if self.after.is_none() {
            self.next_at = None;
        }
        let page = repo.receipt_intent_page(self.account, self.after.as_ref(), 64)?;
        self.after = page.after;
        for row in &page.entries {
            if row.state == ReceiptIntentState::OWED
                && row.device == device.device_id()
                && row.generation == device.generation()
            {
                self.next_at = Some(
                    self.next_at
                        .map_or(row.not_before_ms, |old| old.min(row.not_before_ms)),
                );
            }
        }
        let mut selected = None;
        for row in &page.entries {
            if row.state == ReceiptIntentState::OWED
                && row.not_before_ms <= now_ms
                && row.device == device.device_id()
                && row.generation == device.generation()
                && repo.load_ticket(self.account, row.peer)?.is_some()
            {
                selected = Some(row.peer);
                break;
            }
        }
        let Some(peer) = selected else {
            return Ok(Vec::new());
        };
        let rows = page
            .entries
            .iter()
            .filter(|row| {
                row.state == ReceiptIntentState::OWED
                    && row.not_before_ms <= now_ms
                    && row.peer == peer
                    && row.device == device.device_id()
                    && row.generation == device.generation()
            })
            .cloned()
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Err(MailboxError::StateChanged);
        }
        Ok(rows)
    }
}

/// Every actual live/deferred send checks the current preference, including
/// frozen retry batches prepared before a user disabled outward signals.
/// Unsupported policy emits no signal and leaves its raw settings unchanged;
/// ordinary authoring/receive can proceed while that feature stays read-only.
pub fn receipt_emission_enabled(
    store: &hub_store::Store,
    account: AccountId,
) -> MailboxResult<bool> {
    store.mailbox().receipt_emission_enabled(account)
}

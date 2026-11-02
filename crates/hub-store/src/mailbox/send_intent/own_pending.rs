//! Capacity-deferred own carriers retain the source subject until exact sealed staging succeeds.
use super::*;
use crate::DmSiblingCarrierIntent;
use hub_crypto::DeviceKeyBundle;

impl MailboxRepository<'_> {
    /// Retries one retained source intent without changing its original identity or timestamp.
    /// False leaves its bounded source work pending; a changed source never stages old content.
    pub fn stage_pending_own_history(
        &self,
        device: &DeviceKeyBundle,
        intent: &DmSiblingCarrierIntent,
        now_ms: u64,
        composer: &dyn OwnHistoryComposer,
    ) -> MailboxResult<bool> {
        self.check_current_device(intent.subject.account_id(), device)?;
        let Some(entry) = self
            .store
            .message_archive()
            .carrier_entry_at(intent, now_ms)?
        else {
            return Ok(false);
        };
        let Some(author) = self.prepare_own_history_author(device, composer)? else {
            return Ok(false);
        };
        let tx = crate::durable_write(&self.store.database())?;
        let current = crate::message_archive::carrier::mailbox::load_in_write(&tx, intent.subject)?;
        if current.as_ref() != Some(intent) {
            return Err(MailboxError::StateChanged);
        }
        let staged = own_authoring::stage_entry_in_write(self.store, &tx, &author, intent, &entry)?;
        tx.commit()?;
        Ok(staged)
    }
}

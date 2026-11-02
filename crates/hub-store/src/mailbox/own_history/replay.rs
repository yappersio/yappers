//! Higher-format own-history replay uses original accepted evidence and no new transport signals.

use super::super::{
    MailboxError, MailboxRepository, MailboxResult,
    inbox_state::{ReceiveContent, ReceiveInput},
    parked::ParkedMailbox,
};
use super::{Effect, PreparedOwnHistory};
use hub_crypto::{DeviceKeyBundle, EntropySource};

impl MailboxRepository<'_> {
    /// Revalidates the original parked carrier with current local/revocation witnesses.
    /// The commit requires its exact parked row and original held identity, applies
    /// only shared history semantics, and creates neither a receipt nor an ACK.
    pub fn prepare_own_history_replay(
        &self,
        parked: &ParkedMailbox,
        device: &DeviceKeyBundle,
        retained: &[&DeviceKeyBundle],
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<PreparedOwnHistory> {
        let witness = parked.replay_witness()?;
        let header = parked.header()?;
        let inner = parked.inner()?;
        let input = ReceiveInput {
            account: parked.account(),
            peer: parked.peer(),
            store: parked.store(),
            header: &header,
            inner: &inner,
            copy_keys: &[],
            now_ms: parked.accepted_at_ms(),
            receipt_delay_ms: 5000,
            content: ReceiveContent::UnknownContent,
        };
        let prepared =
            self.prepare_own_history_mode(input, device, retained, entropy, Some(witness))?;
        if prepared.held.packet_id != Some(parked.packet_id()) {
            return Err(MailboxError::ImmutableConflict);
        }
        if matches!(prepared.effect, Effect::NotAddressed) {
            return Err(MailboxError::PendingAuthority);
        }
        Ok(prepared)
    }
}

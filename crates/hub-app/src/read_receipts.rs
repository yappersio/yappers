//! Account-wide read-receipt consent is the latest signed `READ_RECEIPTS` record. The
//! mailbox's local preference row is a cache of that record; this module reads it back after
//! own-account sync and applies it before receipt work.

use crate::{HubApp, RebuildAccountViewError};
use hub_core::ids::AccountId;
use hub_store::mailbox::{MailboxError, receipt_intent::ReceiptPreference};

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadReceiptsError {
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
    #[error(transparent)]
    Mailbox(#[from] MailboxError),
}

/// The account's read-receipt choices among `decoded` (A8, [`hub_core::read_receipts::choose`]).
pub(crate) fn read_receipt_choices<'a>(
    decoded: impl IntoIterator<Item = &'a hub_viewbase::domain::DecodedDomainOperation>,
) -> Vec<hub_core::read_receipts::Choice<hub_core::ids::OperationId>> {
    decoded
        .into_iter()
        .filter_map(|operation| match operation.body() {
            hub_viewbase::domain::DecodedDomainBody::ReadReceipts(receipts) => {
                let unsigned = &operation.operation().unsigned;
                Some(hub_core::read_receipts::Choice {
                    revision: receipts.revision(),
                    created_at_ms: unsigned.id_body.created_at_ms,
                    operation_id: unsigned.operation_id,
                    supersedes: receipts
                        .ext
                        .supersedes
                        .as_ref()
                        .map(|replaced| replaced.as_slice().to_vec())
                        .unwrap_or_default(),
                    adopts: receipts.ext.adopts,
                    enabled: receipts.enabled,
                })
            }
            _ => None,
        })
        .collect()
}

impl HubApp {
    /// The latest signed account setting, or `None` while the account has never set one.
    pub(crate) fn latest_read_receipts(
        &self,
        account: AccountId,
    ) -> Result<Option<bool>, RebuildAccountViewError> {
        let prepared = self.prepare_rebuilt_account_view(account)?;
        let choices = read_receipt_choices(&prepared.base.domain().decoded);
        Ok(hub_core::read_receipts::choose(&choices)
            .0
            .map(|choice| choice.enabled))
    }

    /// Applies the synced setting to this device's mailbox cache. Missing means on.
    pub fn apply_read_receipts_setting(&self, account: AccountId) -> Result<(), String> {
        self.apply_read_receipts_setting_inner(account)
            .map_err(|error| error.to_string())
    }

    fn apply_read_receipts_setting_inner(
        &self,
        account: AccountId,
    ) -> Result<(), ReadReceiptsError> {
        let enabled = self.latest_read_receipts(account)?.unwrap_or(true);
        let preference = if enabled {
            ReceiptPreference::Enabled
        } else {
            ReceiptPreference::Disabled
        };
        let repo = self.store().mailbox();
        if repo.receipt_preference(account)? != preference {
            repo.set_receipt_preference(account, preference)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signed_setting_round_trips_and_updates_the_mailbox_cache() {
        let account = crate::friend_test_support::account::Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            19,
        );
        let now = hub_core::time::unix_now_ms_saturating();
        assert_eq!(account.app.latest_read_receipts(account.id).unwrap(), None);
        account.app.apply_read_receipts_setting(account.id).unwrap();
        assert_eq!(
            account
                .app
                .store()
                .mailbox()
                .receipt_preference(account.id)
                .unwrap(),
            ReceiptPreference::Enabled,
            "a new account defaults on"
        );

        account
            .app
            .account_checkpoints()
            .publish_read_receipts(&account.device, false, now)
            .unwrap();
        assert_eq!(
            account.app.latest_read_receipts(account.id).unwrap(),
            Some(false)
        );
        account.app.apply_read_receipts_setting(account.id).unwrap();
        assert_eq!(
            account
                .app
                .store()
                .mailbox()
                .receipt_preference(account.id)
                .unwrap(),
            ReceiptPreference::Disabled
        );
    }

    /// A8: a choice signed while a clock was far ahead does not outrank every later one: the
    /// next choice, signed on the corrected clock, wins on every device.
    #[test]
    fn a_choice_signed_on_a_clock_far_ahead_does_not_lock_the_setting() {
        let account = crate::friend_test_support::account::Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            20,
        );
        let now = hub_core::time::unix_now_ms_saturating();
        let far = now + 75 * 365 * 24 * 60 * 60 * 1_000;
        let checkpoints = account.app.account_checkpoints();
        checkpoints
            .publish_read_receipts(&account.device, false, far)
            .unwrap();
        assert_eq!(
            account.app.latest_read_receipts(account.id).unwrap(),
            Some(false)
        );
        checkpoints
            .publish_read_receipts(&account.device, true, now)
            .unwrap();
        assert_eq!(
            account.app.latest_read_receipts(account.id).unwrap(),
            Some(true)
        );
        checkpoints
            .publish_read_receipts(&account.device, false, now + 1)
            .unwrap();
        assert_eq!(
            account.app.latest_read_receipts(account.id).unwrap(),
            Some(false)
        );
    }
}

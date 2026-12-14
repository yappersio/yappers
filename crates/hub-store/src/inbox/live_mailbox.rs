//! Friend-only live adapter keeps optional mailbox indexes beside existing authenticated inbox effects.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use hub_crypto::{DeviceKeyBundle, VerifiedPacket, VerifiedReceipt};

impl InboxRepository<'_> {
    /// Runs the existing accepted-artifact authority/inbox transaction and notes
    /// live-held copy IDs after the caller's semantic effect. Space/own-session
    /// handlers keep their separate paths. Optional metadata capacity or future
    /// semantics cannot reject an otherwise valid live receive.
    /// The returned house receipt remains subject to the outward receipt preference.
    pub fn receive_friend_live_with_prepared_authority<F, H>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
        local_device: &DeviceKeyBundle,
        now_ms: u64,
        build_receipt: F,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        H: FnOnce(&redb::WriteTransaction, InboxReceiveKind) -> Result<(), InboxStoreError>,
    {
        let prepared = match self
            .store
            .mailbox()
            .prepare_live_held(verified, local_device, now_ms)
        {
            Ok(prepared) => prepared,
            Err(
                crate::mailbox::MailboxError::Store(error)
                | crate::mailbox::MailboxError::Inbox(InboxStoreError::Store(error)),
            ) => {
                return Err(InboxStoreError::Store(error));
            }
            Err(_) => None,
        };
        self.receive_with_prepared_authority_kind_hook(
            verified,
            prepared_authority,
            build_receipt,
            move |write, kind| {
                hook(write, kind)?;
                if let Some(prepared) = &prepared {
                    match crate::mailbox::inbox_state::live::note_live_held_in_write(
                        self.store, write, prepared, verified,
                    ) {
                        Ok(_) => {}
                        Err(
                            crate::mailbox::MailboxError::Store(error)
                            | crate::mailbox::MailboxError::Inbox(InboxStoreError::Store(error)),
                        ) => {
                            return Err(InboxStoreError::Store(error));
                        }
                        Err(_) => {}
                    }
                }
                Ok(())
            },
        )
    }
}

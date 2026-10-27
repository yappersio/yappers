//! Root mailbox derivation stays inside the already unlocked secret session.

use super::RootVaultSession;
use crate::{CryptoError, mailbox_next::MailboxRootSecrets};
use hub_core::mailbox_next::ids::StoreId;

impl RootVaultSession {
    /// Derives the approved allocation/recovery material from the full normalized
    /// root seed without exposing or reparsing backup words. No device slot key
    /// is derived here; each device proves possession of its own slot key.
    pub fn mailbox_root(&self, store: StoreId) -> Result<MailboxRootSecrets, CryptoError> {
        self.mnemonic.derive_mailbox_root(store)
    }
}

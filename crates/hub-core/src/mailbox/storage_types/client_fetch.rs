//! Local non-authorizing scan hints and bounded future-response evidence (I03).

use crate::mailbox::{
    ids::{CopyId, StoreId},
    mailbox_body,
};
use crate::{bounded::BoundedBytes, ids::AccountId};

mailbox_body! {
    /// A scan continuation hint; it never proves an item was received or ACKed.
    ClientFetchHint, max=128, ext=64, {
        /// Local account whose reader made this scan.
        account: AccountId,
        /// Pinned stable store identity.
        store: StoreId,
        /// Last bounded scan cursor, reset to zero when the sweep completes.
        after_seq: u64,
        /// Whether the store reported further scan work.
        more: bool,
        /// Interpreter level at the last observed response.
        format_level: u32,
    }
}

#[cfg(test)]
mod tests;

mailbox_body! {
    /// Exact unsupported response, retained without accepting its application claims.
    ClientFetchEvidence, max=1048739, ext=64, {
        /// Local account retaining the bounded evidence.
        account: AccountId,
        /// Store connection that supplied these bytes.
        store: StoreId,
        /// Expected Get identity, absent for an unsupported Pending response.
        copy_id: Option<CopyId>,
        /// Exact canonical MailboxFrame including any unsupported payload bytes.
        frame: BoundedBytes<1048576>,
        /// Interpreter level of the failed attempt; retry once after a higher level.
        format_level: u32,
        /// Corrected first observation time, never renewed by identical replay.
        observed_at_ms: u64,
    }
}

//! Authenticated encrypted mailbox evidence retained for a later content decoder.
//! This local E64 row preserves the complete Inner purpose and portable proof (I34).

use super::super::{copy::CopyHeader, ids::StoreId, mailbox_body};
use crate::{bounded::BoundedBytes, codec::CanonicalBytes, ids::AccountId};

mailbox_body! {
    /// Exact accepted mailbox carrier; no decrypted message plaintext is stored here.
    ClientParkedMailbox, max=271923, ext=64, {
        /// Receiving local account whose durable held identity authorizes replay.
        account: AccountId,
        /// Original authenticated contact or the own account for own history.
        peer: AccountId,
        /// Original authenticated source store.
        store: StoreId,
        /// Complete canonical header, including its exact extension region.
        header: CanonicalBytes<CopyHeader, 133>,
        /// Whole canonical Inner bytes, including purpose, authority and encrypted artifact.
        inner: BoundedBytes<271641>,
    }
}

#[cfg(test)]
mod tests;

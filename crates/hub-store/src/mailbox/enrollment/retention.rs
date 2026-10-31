//! Explicit source removal releases advisory enrollment work without touching ready control.
use super::*;
impl MailboxRepository<'_> {
    /// Examines at most three targets and three proposal rows; installed rosters stay untouched.
    pub fn cleanup_store_enrollments(
        &self,
        account: AccountId,
        configured: impl Fn(StoreId) -> bool,
    ) -> MailboxResult<usize> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut removed = std::collections::BTreeSet::new();
        for kind in [b"enrollment/".as_slice(), b"slot-proposals/".as_slice()] {
            let prefix = prefix(kind, account);
            let table = tx.open_table(schema::MAILBOX_CONTROL)?;
            let mut release = Vec::new();
            for item in table.range(prefix.as_slice()..)?.take(MAX_TARGETS) {
                let (key, _) = item?;
                if !key.value().starts_with(&prefix) {
                    break;
                }
                let Some(suffix) = key.value().get(prefix.len()..) else {
                    continue;
                };
                let Ok(bytes) = <[u8; 16]>::try_from(suffix) else {
                    continue;
                };
                let store = StoreId::from_bytes(bytes);
                if !configured(store) {
                    release.push(key.value().to_vec());
                    removed.insert(store);
                }
            }
            drop(table);
            for key in release {
                control::persistence::remove(&tx, schema::MAILBOX_CONTROL, &key)?;
            }
        }
        tx.commit()?;
        Ok(removed.len())
    }
}

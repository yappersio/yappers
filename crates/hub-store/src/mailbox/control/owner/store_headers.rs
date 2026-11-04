//! Bounded routing-header enumeration reads scalar keys without decoding grant
//! ledgers or trusting a row as authorization. Slot preparation verifies each source.
use super::*;

/// Small owned-store routing hints; neither keys nor issues grant network authority.
pub struct OwnedStoreHeaders {
    /// At most 64 cached services, in stable StoreId order.
    pub stores: Vec<StoreId>,
    /// Malformed/extra key observations, isolated from valid cached services.
    pub issues: usize,
}
impl MailboxRepository<'_> {
    /// Reads at most 128 bounded keys and returns at most 64 distinct store hints.
    /// A malformed value is left for its own typed slot preparation; other stores
    /// remain selectable. A hint must still match explicit configuration and a
    /// root-approved current local slot before any authenticated operation.
    pub fn owned_store_headers(&self, account: AccountId) -> MailboxResult<OwnedStoreHeaders> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_STORE_CONTROL)?;
        let mut result = OwnedStoreHeaders {
            stores: Vec::new(),
            issues: 0,
        };
        for (scanned, item) in table.range(account.as_bytes().as_slice()..)?.enumerate() {
            let (key, _) = item?;
            if !key.value().starts_with(account.as_bytes()) {
                break;
            }
            if scanned == 128 {
                result.issues += 1;
                break;
            }
            let Some(tail) = key.value().strip_prefix(account.as_bytes().as_slice()) else {
                result.issues += 1;
                continue;
            };
            let Ok(bytes) = <[u8; 16]>::try_from(tail) else {
                result.issues += 1;
                continue;
            };
            let service = StoreId::from_bytes(bytes);
            if service.is_zero()
                || result.stores.len() == hub_core::mailbox::sync_types::MAX_OWNED_STORES
            {
                result.issues += 1;
                continue;
            }
            result.stores.push(service);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    //! Routing keys never masquerade as verified roster/slot state.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::mailbox::test_support::{Fixture, owner_image, owner_service};

    #[test]
    fn owned_store_headers_isolates_bad_keys_and_leaves_bad_values_for_their_own_slot() {
        let f = Fixture::new();
        let account = f.local.account();
        let prepared = f
            .store
            .mailbox()
            .prepare_control_image(account, owner_image(&f, 1, 1, 1), |_| {
                Some(owner_service().public_key())
            })
            .unwrap();
        f.store.mailbox().install_control_image(prepared).unwrap();
        let known = f.store.mailbox().owned_store_headers(account).unwrap();
        assert_eq!(known.stores, Fixture::stores());
        assert_eq!(known.issues, 0);
        let extra = StoreId::from_bytes([99; 16]);
        let tx = crate::durable_write(&f.store.database()).unwrap();
        let malformed = [account.as_bytes().as_slice(), &[0; 17]].concat();
        tx.open_table(schema::MAILBOX_STORE_CONTROL)
            .unwrap()
            .insert(malformed.as_slice(), &[9][..])
            .unwrap();
        tx.open_table(schema::MAILBOX_STORE_CONTROL)
            .unwrap()
            .insert(store_key(account, extra).as_slice(), &[9][..])
            .unwrap();
        tx.commit().unwrap();
        let headers = f.store.mailbox().owned_store_headers(account).unwrap();
        assert_eq!(headers.stores.len(), 3);
        assert!(
            Fixture::stores()
                .iter()
                .all(|store| headers.stores.contains(store))
        );
        assert!(headers.stores.contains(&extra));
        assert_eq!(headers.issues, 1);
        assert!(f.store.mailbox().store_control(account, extra).is_err());
        assert!(
            f.store
                .mailbox()
                .owned_store_headers(f.peer.account())
                .unwrap()
                .stores
                .is_empty()
        );
    }
}

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};

use hub_core::ids::{AccountId, DocumentId, RoomId};

type DocumentOwnerKey = (AccountId, DocumentId);
type WeakDocumentOwner = Weak<Mutex<()>>;

#[derive(Default)]
pub(crate) struct DocumentOwners {
    owners: Mutex<BTreeMap<DocumentOwnerKey, WeakDocumentOwner>>,
}

impl DocumentOwners {
    pub(crate) fn owner(
        &self,
        account_id: AccountId,
        document_id: DocumentId,
    ) -> Result<Arc<Mutex<()>>, DocumentOwnerError> {
        let mut owners = self
            .owners
            .lock()
            .map_err(|_| DocumentOwnerError::RegistryUnavailable)?;
        owners.retain(|_, owner| owner.strong_count() > 0);
        if let Some(owner) = owners
            .get(&(account_id, document_id))
            .and_then(Weak::upgrade)
        {
            return Ok(owner);
        }
        let owner = Arc::new(Mutex::new(()));
        owners.insert((account_id, document_id), Arc::downgrade(&owner));
        Ok(owner)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DocumentOwnerError {
    #[error("document owner registry is unavailable")]
    RegistryUnavailable,
}

#[derive(Default)]
pub(crate) struct RoomOwners {
    owners: Mutex<BTreeMap<RoomId, WeakDocumentOwner>>,
}

impl RoomOwners {
    pub(crate) fn owner(&self, room_id: RoomId) -> Result<Arc<Mutex<()>>, DocumentOwnerError> {
        let mut owners = self
            .owners
            .lock()
            .map_err(|_| DocumentOwnerError::RegistryUnavailable)?;
        owners.retain(|_, owner| owner.strong_count() > 0);
        if let Some(owner) = owners.get(&room_id).and_then(Weak::upgrade) {
            return Ok(owner);
        }
        let owner = Arc::new(Mutex::new(()));
        owners.insert(room_id, Arc::downgrade(&owner));
        Ok(owner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_core::ids::RoomId;

    use super::RoomOwners;

    #[test]
    fn room_owner_serializes_every_document_in_one_room() {
        let owners = RoomOwners::default();
        let room = RoomId::from_bytes([1; 32]);

        let first = owners.owner(room).unwrap();
        let second = owners.owner(room).unwrap();
        let other = owners.owner(RoomId::from_bytes([2; 32])).unwrap();

        assert!(Arc::ptr_eq(&first, &second));
        assert!(!Arc::ptr_eq(&first, &other));
    }
}

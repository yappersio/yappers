use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};

use hub_core::ids::{AccountId, DocumentId, RoomDocumentId};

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
pub(crate) struct RoomDocumentOwners {
    owners: Mutex<BTreeMap<RoomDocumentId, WeakDocumentOwner>>,
}

impl RoomDocumentOwners {
    pub(crate) fn owner(
        &self,
        document_id: RoomDocumentId,
    ) -> Result<Arc<Mutex<()>>, DocumentOwnerError> {
        let mut owners = self
            .owners
            .lock()
            .map_err(|_| DocumentOwnerError::RegistryUnavailable)?;
        owners.retain(|_, owner| owner.strong_count() > 0);
        if let Some(owner) = owners.get(&document_id).and_then(Weak::upgrade) {
            return Ok(owner);
        }
        let owner = Arc::new(Mutex::new(()));
        owners.insert(document_id, Arc::downgrade(&owner));
        Ok(owner)
    }
}

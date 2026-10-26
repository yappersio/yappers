//! Bounded request-local staging over one redb transaction. I01/I03: rejecting
//! one grouped mutation discards only its writes; success escapes after Immediate.

mod scan;

use std::{cell::RefCell, collections::BTreeMap};

use redb::{Durability, ReadableTable, TableHandle};

use crate::{Result, StoreError, schema::BytesTable, tables::ReadTables};

const MAX_STAGED_BYTES: usize = 64 * 1024 * 1024;
type RowKey = (String, Vec<u8>);

struct Change {
    table: BytesTable,
    value: Option<Vec<u8>>,
}

#[derive(Default)]
struct Changes {
    rows: BTreeMap<RowKey, Change>,
    bytes: usize,
    protected: bool,
}

impl Changes {
    fn charge(key: &RowKey, value: &Option<Vec<u8>>) -> Result<usize> {
        key.0
            .len()
            .checked_add(key.1.len())
            .and_then(|n| n.checked_add(value.as_ref().map_or(0, Vec::len)))
            .and_then(|n| n.checked_add(128))
            .ok_or(StoreError::Full)
    }

    fn insert(&mut self, key: RowKey, change: Change, other_bytes: usize) -> Result<()> {
        let old = self
            .rows
            .get(&key)
            .map(|old| Self::charge(&key, &old.value))
            .transpose()?
            .unwrap_or(0);
        let new = self
            .bytes
            .checked_sub(old)
            .and_then(|n| n.checked_add(Self::charge(&key, &change.value).ok()?))
            .ok_or(StoreError::Full)?;
        if new
            .checked_add(other_bytes)
            .is_none_or(|n| n > MAX_STAGED_BYTES)
        {
            return Err(StoreError::RetryLater);
        }
        self.rows.insert(key, change);
        self.bytes = new;
        Ok(())
    }
}

/// Internal transaction with a disposable current request and accepted group view.
pub(crate) struct WriteTransaction {
    base: redb::WriteTransaction,
    accepted: RefCell<Changes>,
    request: RefCell<Changes>,
}

impl WriteTransaction {
    pub(crate) fn mark_control_growth(&self) -> Result<()> {
        self.request
            .try_borrow_mut()
            .map_err(|_| StoreError::Poisoned)?
            .protected = true;
        Ok(())
    }
    pub(crate) fn protects_headroom(&self) -> Result<bool> {
        let request = self
            .request
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        let accepted = self
            .accepted
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        Ok(request.protected
            || accepted.protected
            || request
                .rows
                .values()
                .chain(accepted.rows.values())
                .any(|change| {
                    change.value.is_some()
                        && crate::schema::PROTECTED_TABLES
                            .iter()
                            .any(|table| table.name() == change.table.name())
                }))
    }
    pub(crate) fn new(mut base: redb::WriteTransaction) -> Result<Self> {
        base.set_durability(Durability::Immediate)?;
        Ok(Self {
            base,
            accepted: RefCell::new(Changes::default()),
            request: RefCell::new(Changes::default()),
        })
    }

    pub(crate) fn put(&self, table: BytesTable, key: &[u8], value: Option<Vec<u8>>) -> Result<()> {
        let accepted = self
            .accepted
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        self.request
            .try_borrow_mut()
            .map_err(|_| StoreError::Poisoned)?
            .insert(
                (table.name().to_owned(), key.to_vec()),
                Change { table, value },
                accepted.bytes,
            )
    }

    /// Makes the successful request visible to later requests in the same group.
    pub(crate) fn accept_request(&self) -> Result<()> {
        let request = std::mem::take(
            &mut *self
                .request
                .try_borrow_mut()
                .map_err(|_| StoreError::Poisoned)?,
        );
        let mut accepted = self
            .accepted
            .try_borrow_mut()
            .map_err(|_| StoreError::Poisoned)?;
        accepted.protected |= request.protected;
        for (key, change) in request.rows {
            accepted.insert(key, change, 0)?;
        }
        Ok(())
    }

    /// Cancels a failed request without undoing any preceding accepted request.
    pub(crate) fn reject_request(&self) -> Result<()> {
        *self
            .request
            .try_borrow_mut()
            .map_err(|_| StoreError::Poisoned)? = Changes::default();
        Ok(())
    }

    pub(crate) fn commit(self) -> Result<()> {
        self.accept_request()?;
        for ((_, key), change) in self.accepted.into_inner().rows {
            let mut table = self.base.open_table(change.table)?;
            match change.value {
                Some(value) => {
                    table.insert(key.as_slice(), value.as_slice())?;
                }
                None => {
                    table.remove(key.as_slice())?;
                }
            }
        }
        self.base.commit()?;
        Ok(())
    }
}

impl ReadTables for WriteTransaction {
    fn read_bytes(&self, table: BytesTable, key: &[u8], max: usize) -> Result<Option<Vec<u8>>> {
        let row = (table.name().to_owned(), key.to_vec());
        let request = self
            .request
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        let accepted = self
            .accepted
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        if let Some(change) = request.rows.get(&row).or_else(|| accepted.rows.get(&row)) {
            if change.value.as_ref().is_some_and(|value| value.len() > max) {
                return Err(StoreError::Integrity);
            }
            return Ok(change.value.clone());
        }
        let table = self.base.open_table(table)?;
        table
            .get(key)?
            .map(|value| {
                if value.value().len() > max {
                    return Err(StoreError::Integrity);
                }
                Ok(value.value().to_vec())
            })
            .transpose()
    }

    fn scan(
        &self,
        table: BytesTable,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
        bytes: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        scan::scan(self, table, prefix, after, limit, bytes)
    }
}

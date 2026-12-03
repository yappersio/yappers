//! Bounded request-local staging over one redb transaction. I01/I03: rejecting
//! one grouped mutation discards only its writes; success escapes after Immediate.

mod scan;

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};

use redb::{Durability, ReadableTable, TableHandle};

use crate::{Result, StoreError, schema::BytesTable, tables::ReadTables};

/// bound: object -- the size of one item; nothing accumulates.
const MAX_STAGED_BYTES: usize = 64 * 1024 * 1024;
type RowKey = (String, Vec<u8>);

struct Change {
    table: BytesTable,
    value: Option<Vec<u8>>,
    protected: bool,
}

#[derive(Default)]
struct Changes {
    rows: BTreeMap<RowKey, Change>,
    bytes: usize,
    protected: bool,
    /// Resident inbox body growth: it may use the inbox reserve, never the body floor.
    bodies: bool,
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
    restrictive_control: Cell<bool>,
    /// The store's service day (`standing.rs`), set on message transactions.
    service_day: Cell<Option<u64>>,
}

impl WriteTransaction {
    pub(crate) fn set_service_day(&self, day: u64) {
        self.service_day.set(Some(day));
    }
    /// The service day this transaction runs on; None outside message writes.
    pub(crate) fn service_day(&self) -> Option<u64> {
        self.service_day.get()
    }
    pub(crate) fn mark_control_growth(&self) -> Result<()> {
        self.request
            .try_borrow_mut()
            .map_err(|_| StoreError::Poisoned)?
            .protected = true;
        Ok(())
    }
    /// Marks resident inbox body growth: the commit must leave the body floor free.
    pub(crate) fn mark_body_growth(&self) -> Result<()> {
        self.request
            .try_borrow_mut()
            .map_err(|_| StoreError::Poisoned)?
            .bodies = true;
        Ok(())
    }
    /// Whether the current request alone grows resident inbox bodies.
    pub(crate) fn request_grows_bodies(&self) -> Result<bool> {
        Ok(self
            .request
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?
            .bodies)
    }
    /// Whether the request or an accepted group member grows resident inbox bodies.
    /// Restrictive control never exempts body growth.
    pub(crate) fn grows_bodies(&self) -> Result<bool> {
        let request = self
            .request
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        let accepted = self
            .accepted
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        Ok(request.bodies || accepted.bodies)
    }
    /// Root-authenticated control whose full charge does not grow may release rights
    /// even while earlier use exceeds the configured budget or physical reserve.
    pub(crate) fn allow_restrictive_control(&self) {
        self.restrictive_control.set(true);
    }
    /// Reclassifies only this request's verified nongrowing grant decisions.
    /// Previously accepted group members and explicit growth marks stay protected.
    pub(crate) fn allow_restrictive_grants(&self) -> Result<()> {
        let mut request = self
            .request
            .try_borrow_mut()
            .map_err(|_| StoreError::Poisoned)?;
        for change in request.rows.values_mut() {
            if [crate::schema::GRANTS, crate::schema::GRANT_ORDER]
                .iter()
                .any(|table| table.name() == change.table.name())
            {
                change.protected = false;
            }
        }
        Ok(())
    }
    /// Whether the current request alone grows protected data.
    pub(crate) fn request_protected(&self) -> Result<bool> {
        if self.restrictive_control.get() {
            return Ok(false);
        }
        let request = self
            .request
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        Ok(request.protected || request.rows.values().any(|change| change.protected))
    }
    pub(crate) fn protects_headroom(&self) -> Result<bool> {
        if self.restrictive_control.get() {
            return Ok(false);
        }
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
                .any(|change| change.protected))
    }
    pub(crate) fn new(mut base: redb::WriteTransaction) -> Result<Self> {
        base.set_durability(Durability::Immediate)?;
        Ok(Self {
            base,
            accepted: RefCell::new(Changes::default()),
            request: RefCell::new(Changes::default()),
            restrictive_control: Cell::new(false),
            service_day: Cell::new(None),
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
                Change {
                    table,
                    protected: value.is_some()
                        && crate::schema::PROTECTED_TABLES
                            .iter()
                            .any(|protected| protected.name() == table.name()),
                    value,
                },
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
        accepted.protected |=
            request.protected || request.rows.values().any(|change| change.protected);
        accepted.bodies |= request.bodies;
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

    /// Conservative copy-on-write headroom checked before a separate ledger advances.
    /// The backend also checks actual writes, including later external space loss.
    pub(crate) fn preflight_bytes(&self) -> Result<u64> {
        let request = self
            .request
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        let accepted = self
            .accepted
            .try_borrow()
            .map_err(|_| StoreError::Poisoned)?;
        let bytes = request
            .bytes
            .checked_add(accepted.bytes)
            .ok_or(StoreError::Full)?;
        let rows = request
            .rows
            .len()
            .checked_add(accepted.rows.len())
            .ok_or(StoreError::Full)?;
        // Bound a full 32-level copy-on-write path per row and commit bookkeeping.
        u64::try_from(bytes)
            .ok()
            .and_then(|bytes| bytes.checked_mul(2))
            .and_then(|bytes| bytes.checked_add(u64::try_from(rows).ok()?.checked_mul(256 * 1024)?))
            .and_then(|bytes| bytes.checked_add(1024 * 1024))
            .ok_or(StoreError::Full)
    }

    /// Applies all validated rows without publishing the redb root.
    pub(crate) fn prepare(self) -> Result<redb::WriteTransaction> {
        self.accept_request()?;
        let mut current_table = None;
        let mut current_name = None;
        for ((name, key), change) in self.accepted.into_inner().rows {
            if current_name.as_ref() != Some(&name) {
                drop(current_table.take());
                current_table = Some(self.base.open_table(change.table)?);
                current_name = Some(name);
            }
            let table = current_table.as_mut().ok_or(StoreError::Integrity)?;
            match change.value {
                Some(value) => {
                    table.insert(key.as_slice(), value.as_slice())?;
                }
                None => {
                    table.remove(key.as_slice())?;
                }
            }
        }
        drop(current_table);
        Ok(self.base)
    }

    pub(crate) fn commit(self) -> Result<()> {
        self.prepare()?.commit()?;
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

#[cfg(test)]
mod tests;

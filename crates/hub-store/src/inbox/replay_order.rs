//! Schema 119 (R01): the store-wide admission order of the replay bindings, so the oldest goes
//! once all senders together hold more than [`MAX_REPLAY_BINDINGS`]. Two rows per binding: `o`
//! and the order, naming the binding key, and `b` and the binding key, holding the order. The
//! order is derived from the bindings: the deferred inbox repair keeps every order whose two
//! rows agree and appends the other bindings in key order, as the schema 119 step does for a
//! store that held bindings before.

use std::collections::{BTreeMap, BTreeSet};

use redb::{ReadableTable, ReadableTableMetadata};

use crate::{StoreError, StoreResult, schema};

use super::{InboxStoreError, repository::REPLAY_BINDING_KEY_BYTES};

/// The most replay bindings the store keeps across all senders (R01). Each sender keeps its
/// own [`super::repository::REPLAY_WINDOW`] too; this bounds the senders together, so new
/// device generations and contacts cannot grow the receipt metadata without end.
pub(super) const MAX_REPLAY_BINDINGS: u64 = 65_536;
const ORDER_PREFIX: u8 = b'o';
const BINDING_PREFIX: u8 = b'b';

#[cfg(test)]
thread_local! {
    static TEST_BINDING_LIMIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Test-only: lowers the store-wide binding bound while the guard lives.
#[cfg(test)]
pub(super) struct TestBindingLimit(Option<u64>);

#[cfg(test)]
impl Drop for TestBindingLimit {
    fn drop(&mut self) {
        TEST_BINDING_LIMIT.set(self.0);
    }
}

#[cfg(test)]
pub(super) fn test_binding_limit(limit: u64) -> TestBindingLimit {
    TestBindingLimit(TEST_BINDING_LIMIT.replace(Some(limit)))
}

pub(super) fn binding_limit() -> u64 {
    #[cfg(test)]
    if let Some(limit) = TEST_BINDING_LIMIT.get() {
        return limit;
    }
    MAX_REPLAY_BINDINGS
}

fn order_key(order: u64) -> [u8; 9] {
    let mut key = [ORDER_PREFIX; 9];
    key[1..].copy_from_slice(&order.to_be_bytes());
    key
}

fn binding_row_key(binding: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(1 + binding.len());
    key.push(BINDING_PREFIX);
    key.extend_from_slice(binding);
    key
}

fn decode_order(bytes: &[u8]) -> Option<u64> {
    <[u8; 8]>::try_from(bytes)
        .ok()
        .map(u64::from_be_bytes)
        .filter(|order| *order > 0)
}

/// Gives `binding` the newest order, moving it there when it already has one.
pub(super) fn append(
    write: &redb::WriteTransaction,
    binding: &[u8],
) -> Result<(), InboxStoreError> {
    let mut table = write
        .open_table(schema::REPLAY_ORDER)
        .map_err(StoreError::from)?;
    let previous = table
        .remove(binding_row_key(binding).as_slice())
        .map_err(StoreError::from)?
        .and_then(|value| decode_order(value.value()));
    if let Some(previous) = previous {
        table
            .remove(order_key(previous).as_slice())
            .map_err(StoreError::from)?;
    }
    let newest = table
        .range::<&[u8]>(order_key(0).as_slice()..=order_key(u64::MAX).as_slice())
        .map_err(StoreError::from)?
        .next_back()
        .transpose()
        .map_err(StoreError::from)?
        .map(|(key, _)| u64::from_be_bytes(key.value()[1..].try_into().expect("order key")))
        .unwrap_or(0);
    let order = newest
        .checked_add(1)
        .ok_or(InboxStoreError::Corrupt("replay order overflow"))?;
    table
        .insert(order_key(order).as_slice(), binding)
        .map_err(StoreError::from)?;
    table
        .insert(
            binding_row_key(binding).as_slice(),
            order.to_be_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}

/// Drops the order of `binding`, whose row the caller removes.
pub(super) fn remove(
    write: &redb::WriteTransaction,
    binding: &[u8],
) -> Result<(), InboxStoreError> {
    let mut table = write
        .open_table(schema::REPLAY_ORDER)
        .map_err(StoreError::from)?;
    let order = table
        .remove(binding_row_key(binding).as_slice())
        .map_err(StoreError::from)?
        .and_then(|value| decode_order(value.value()));
    if let Some(order) = order {
        table
            .remove(order_key(order).as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(())
}

/// The binding key with the oldest order, if any binding has one.
pub(super) fn oldest(write: &redb::WriteTransaction) -> Result<Option<Vec<u8>>, InboxStoreError> {
    let table = write
        .open_table(schema::REPLAY_ORDER)
        .map_err(StoreError::from)?;
    let oldest = table
        .range::<&[u8]>(order_key(0).as_slice()..=order_key(u64::MAX).as_slice())
        .map_err(StoreError::from)?
        .next()
        .transpose()
        .map_err(StoreError::from)?
        .map(|(_, value)| value.value().to_vec());
    if oldest
        .as_ref()
        .is_some_and(|binding| binding.len() != REPLAY_BINDING_KEY_BYTES)
    {
        return Err(InboxStoreError::Corrupt(
            "replay order names an invalid binding",
        ));
    }
    Ok(oldest)
}

/// Rewrites the order rows from the bindings: an order whose two rows agree is kept, and every
/// other binding is appended after the kept ones, in key order. For a fresh store, the schema
/// 119 step and the deferred inbox repair.
pub(crate) fn initialize_or_repair_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    let bindings = write
        .open_table(schema::REPLAY_BINDINGS)?
        .iter()?
        .map(|entry| Ok(entry?.0.value().to_vec()))
        .collect::<StoreResult<Vec<_>>>()?;
    let mut table = write.open_table(schema::REPLAY_ORDER)?;
    let mut kept = BTreeMap::new();
    for binding in &bindings {
        let Some(order) = table
            .get(binding_row_key(binding).as_slice())?
            .and_then(|value| decode_order(value.value()))
        else {
            continue;
        };
        if table
            .get(order_key(order).as_slice())?
            .is_some_and(|value| value.value() == binding.as_slice())
        {
            kept.insert(order, binding.clone());
        }
    }
    table.retain(|_, _| false)?;
    let mut newest = kept.last_key_value().map_or(0, |(order, _)| *order);
    let ordered = kept.values().cloned().collect::<BTreeSet<_>>();
    let appended = bindings
        .into_iter()
        .filter(|binding| !ordered.contains(binding))
        .map(|binding| {
            newest = newest
                .checked_add(1)
                .ok_or(StoreError::Corrupt("replay order overflow"))?;
            Ok((newest, binding))
        })
        .collect::<StoreResult<Vec<_>>>()?;
    for (order, binding) in kept.into_iter().chain(appended) {
        table.insert(order_key(order).as_slice(), binding.as_slice())?;
        table.insert(
            binding_row_key(&binding).as_slice(),
            order.to_be_bytes().as_slice(),
        )?;
    }
    Ok(())
}

/// Checks that the order rows are exactly two per binding and agree with each other.
pub(super) fn audit_in_read(read: &redb::ReadTransaction) -> StoreResult<()> {
    let bindings = read.open_table(schema::REPLAY_BINDINGS)?;
    let table = read.open_table(schema::REPLAY_ORDER)?;
    if bindings.len()?.checked_mul(2) != Some(table.len()?) {
        return Err(StoreError::Corrupt(
            "replay order disagrees with replay bindings",
        ));
    }
    for entry in bindings.iter()? {
        let (binding, _) = entry?;
        let order = table
            .get(binding_row_key(binding.value()).as_slice())?
            .and_then(|value| decode_order(value.value()))
            .ok_or(StoreError::Corrupt("replay binding has no order"))?;
        if !table
            .get(order_key(order).as_slice())?
            .is_some_and(|value| value.value() == binding.value())
        {
            return Err(StoreError::Corrupt(
                "replay order disagrees with replay bindings",
            ));
        }
    }
    Ok(())
}

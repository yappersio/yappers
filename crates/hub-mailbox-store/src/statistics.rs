//! Local admin statistics read one committed counter row and the resident table's entry count.
//! No message body, account identifier, grant or unbounded table scan is exposed.
use crate::{Result, Store, counters, schema};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

/// Committed current-format charges and body count, distinct from delivery or holder evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Statistics {
    /// Stored encrypted bodies, excluding terminal replay fences.
    pub resident_items: u64,
    /// Canonical encoded bytes of those resident bodies.
    pub resident_bytes: u64,
    /// Accepted identities with reserved live/terminal replay protection.
    pub retained_identities: u64,
    /// Reserved terminal/index bytes, not resident ciphertext bytes.
    pub terminal_bytes: u64,
    /// Charged current/candidate/retired encrypted record bytes.
    pub record_bytes: u64,
    /// Charged current and retired control bytes.
    pub control_bytes: u64,
    /// Allocations with installed message-store control.
    pub allocations: u32,
}
impl Store {
    /// Reads bounded local diagnostics from one consistent transaction; never authenticates an account actor.
    pub fn statistics(&self) -> Result<Statistics> {
        let read = self.db.begin_read()?;
        let usage = counters::global(&read)?;
        let bodies = read.open_table(schema::COPY_BODIES)?;
        let resident_items = bodies.len()?;
        let mut resident_bytes = 0_u64;
        for entry in bodies.iter()? {
            let (_, value) = entry?;
            resident_bytes = resident_bytes.saturating_add(value.value().len() as u64);
        }
        Ok(Statistics {
            resident_items,
            resident_bytes,
            retained_identities: usage.terminal_entries,
            terminal_bytes: usage.terminal_bytes,
            record_bytes: usage.record_bytes,
            control_bytes: usage.control_bytes,
            allocations: usage.allocations,
        })
    }
}

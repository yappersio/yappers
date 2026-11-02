//! Content-free current transport observations read compact metadata only.
//! Displaying past custody never loads or regenerates a frozen packet/Inner.
use super::*;

/// Current durable work/progress facts, without body bytes or private capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendObservation {
    /// Monotonic user progress; only authenticated device signals exceed Sent.
    pub progress: DeliveryProgress,
    /// Current bounded work state, separate from visible positive evidence.
    pub phase: SendPhase,
    /// Any current/prior authorized copy has ever received committed evidence.
    pub ever_committed: bool,
    /// Latched completion of required placement or permitted device persistence.
    pub hard_complete: bool,
    /// Earliest remaining current work time, or u64::MAX when no work is due.
    pub due_at_ms: u64,
}
impl MailboxRepository<'_> {
    /// Point-reads compact evidence without reading the frozen/artifact tables.
    /// Missing/unknown/corrupt metadata never manufactures a positive result.
    pub fn send_observation(&self, key: SendKey) -> MailboxResult<Option<SendObservation>> {
        let read = self.store.database().begin_read()?;
        let raw = read
            .open_table(schema::MAILBOX_SEND_META)?
            .get(key.encode().as_slice())?
            .map(|value| value.value().to_vec());
        let Some(raw) = raw else {
            return Ok(None);
        };
        let row: ClientSendRow = persistence::decode(&raw)?;
        if SendKey::of(&row) != key {
            return Err(MailboxError::Integrity("send key mismatch"));
        }
        let mut ever_committed = false;
        for exact in row.destinations.as_slice() {
            let destination = exact.decode()?;
            ever_committed |= destination.ever_committed;
            for prior in destination.prior.as_slice() {
                ever_committed |= prior.decode()?.ever_committed;
            }
        }
        Ok(Some(SendObservation {
            progress: row.progress,
            phase: row.phase,
            ever_committed,
            hard_complete: row.hard_complete,
            due_at_ms: row.due_at_ms,
        }))
    }
}

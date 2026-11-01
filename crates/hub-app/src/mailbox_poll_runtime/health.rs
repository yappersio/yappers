//! Settings observe existing receive results; reading health starts no network work.
use super::{MailboxPollHandle, MailboxPollRuntimeOutcome};

/// The latest bounded mailbox connection observation, never a message receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryHealth {
    /// No completed connection attempt is available.
    Unknown,
    /// Every selected store established a reader.
    Healthy,
    /// At least one selected store could not establish a reader.
    Degraded,
    /// No selected store established a reader, or the receive owner stopped.
    Unavailable,
}

impl MailboxPollHandle {
    pub(crate) fn delivery_health(&self) -> DeliveryHealth {
        if self.0.is_closed() {
            return DeliveryHealth::Unavailable;
        }
        let snapshot = *self.1.borrow();
        match snapshot.map(|s| s.outcome) {
            Some(
                MailboxPollRuntimeOutcome::Completed(r) | MailboxPollRuntimeOutcome::Failed(r),
            ) if r.stores_selected > 0 => {
                if r.stores_connected == 0 {
                    DeliveryHealth::Unavailable
                } else if r.stores_connected < r.stores_selected {
                    DeliveryHealth::Degraded
                } else {
                    DeliveryHealth::Healthy
                }
            }
            _ => DeliveryHealth::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MailboxPollReport, MailboxPollRuntimeSnapshot, MailboxPollTrigger};

    #[test]
    fn health_requires_observed_connections_and_a_live_owner() {
        let (commands, receiver) = tokio::sync::mpsc::channel(1);
        let (updates, snapshots) = tokio::sync::watch::channel(None);
        let handle = MailboxPollHandle(commands, snapshots);
        assert_eq!(handle.delivery_health(), DeliveryHealth::Unknown);
        for (selected, connected, expected) in [
            (0, 0, DeliveryHealth::Unknown),
            (2, 0, DeliveryHealth::Unavailable),
            (2, 1, DeliveryHealth::Degraded),
            (2, 2, DeliveryHealth::Healthy),
        ] {
            updates.send_replace(Some(MailboxPollRuntimeSnapshot {
                trigger: MailboxPollTrigger::Manual,
                outcome: MailboxPollRuntimeOutcome::Completed(MailboxPollReport {
                    stores_selected: selected,
                    stores_connected: connected,
                    ..MailboxPollReport::default()
                }),
            }));
            assert_eq!(handle.delivery_health(), expected);
        }
        updates.send_replace(Some(MailboxPollRuntimeSnapshot {
            trigger: MailboxPollTrigger::Manual,
            outcome: MailboxPollRuntimeOutcome::Running,
        }));
        assert_eq!(handle.delivery_health(), DeliveryHealth::Unknown);
        drop(receiver);
        assert_eq!(handle.delivery_health(), DeliveryHealth::Unavailable);
    }
}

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
    pub(crate) fn delivery_health(
        &self,
        providers: &[hub_core::mailbox::ids::StoreId],
    ) -> DeliveryHealth {
        if self.0.is_closed() {
            return DeliveryHealth::Unavailable;
        }
        let snapshot = *self.1.borrow();
        match snapshot.map(|s| s.outcome) {
            Some(
                MailboxPollRuntimeOutcome::Completed(r) | MailboxPollRuntimeOutcome::Failed(r),
            ) if r.stores_selected > 0 => {
                let selected = r
                    .selected_store_ids
                    .into_iter()
                    .flatten()
                    .filter(|store| providers.contains(store))
                    .count();
                let connected = r
                    .connected_store_ids
                    .into_iter()
                    .flatten()
                    .filter(|store| providers.contains(store))
                    .count();
                if selected == 0 {
                    DeliveryHealth::Unknown
                } else if connected == 0 {
                    DeliveryHealth::Unavailable
                } else if connected < selected {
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
        let providers = [
            hub_core::mailbox::ids::StoreId::from_bytes([1; 16]),
            hub_core::mailbox::ids::StoreId::from_bytes([2; 16]),
        ];
        assert_eq!(handle.delivery_health(&providers), DeliveryHealth::Unknown);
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
                    selected_store_ids: std::array::from_fn(|i| {
                        (i < selected as usize).then_some(providers[i])
                    }),
                    connected_store_ids: std::array::from_fn(|i| {
                        (i < connected as usize).then_some(providers[i])
                    }),
                    ..MailboxPollReport::default()
                }),
                last_checked_at_ms: 0,
            }));
            assert_eq!(handle.delivery_health(&providers), expected);
        }
        updates.send_replace(Some(MailboxPollRuntimeSnapshot {
            trigger: MailboxPollTrigger::Manual,
            outcome: MailboxPollRuntimeOutcome::Running,
            last_checked_at_ms: 0,
        }));
        assert_eq!(handle.delivery_health(&providers), DeliveryHealth::Unknown);
        drop(receiver);
        assert_eq!(
            handle.delivery_health(&providers),
            DeliveryHealth::Unavailable
        );
    }

    #[test]
    fn retained_store_failure_does_not_degrade_current_providers() {
        use crate::{MailboxPollReport, MailboxPollRuntimeSnapshot, MailboxPollTrigger};
        use hub_core::mailbox::ids::StoreId;
        let current = StoreId::from_bytes([1; 16]);
        let retired = StoreId::from_bytes([2; 16]);
        let (commands, _receiver) = tokio::sync::mpsc::channel(1);
        let (_updates, snapshots) = tokio::sync::watch::channel(Some(MailboxPollRuntimeSnapshot {
            trigger: MailboxPollTrigger::Manual,
            outcome: MailboxPollRuntimeOutcome::Completed(MailboxPollReport {
                stores_selected: 2,
                stores_connected: 1,
                selected_store_ids: [Some(current), Some(retired)],
                connected_store_ids: [Some(current), None],
                ..MailboxPollReport::default()
            }),
            last_checked_at_ms: 0,
        }));
        let handle = MailboxPollHandle(commands, snapshots);
        assert_eq!(handle.delivery_health(&[current]), DeliveryHealth::Healthy);
        assert_eq!(
            handle.delivery_health(&[current, retired]),
            DeliveryHealth::Degraded
        );
        assert_eq!(
            handle.delivery_health(&[retired]),
            DeliveryHealth::Unavailable
        );
        assert_eq!(
            handle.delivery_health(&[StoreId::from_bytes([3; 16])]),
            DeliveryHealth::Unknown
        );
    }
}

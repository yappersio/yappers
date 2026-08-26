use std::{collections::BTreeSet, time::Duration};

use hub_app::{StateInvalidation, StateInvalidationScope};
use hub_core::ids::AccountId;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::broadcast::error::RecvError;

use crate::state::{DesktopState, encode_id};

pub(crate) const STATE_CHANGED_EVENT: &str = "app-state-changed";
const INVALIDATION_BATCH_WINDOW: Duration = Duration::from_millis(16);
const MAX_INVALIDATION_BATCH_EVENTS: usize = 64;
const MAX_TAURI_INVALIDATION_SCOPES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum InvalidationScope {
    Account,
    Conversation {
        peer_account_id: String,
    },
    Activity,
    Delivery {
        peer_account_id: String,
        delivery_id: String,
    },
    SpaceList,
    Space {
        space_id: String,
    },
    SpaceChannel {
        space_id: String,
        channel_id: String,
    },
    SpaceLifecycle {
        space_id: String,
    },
    SpaceJoinRequests {
        space_id: String,
    },
    SpaceRuntime {
        space_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppInvalidatedEvent {
    pub revision: u64,
    pub account_id: Option<String>,
    pub session_id: u64,
    pub full: bool,
    pub scopes: Vec<InvalidationScope>,
}

pub(crate) fn spawn(app: AppHandle) {
    let mut invalidations = app.state::<DesktopState>().subscribe_state_invalidations();
    tauri::async_runtime::spawn(async move {
        let mut last_sequence = None;
        let mut pending_full = false;
        loop {
            let first = match invalidations.recv().await {
                Ok(invalidation) => invalidation,
                Err(RecvError::Lagged(_)) => {
                    pending_full = true;
                    continue;
                }
                Err(RecvError::Closed) => return,
            };
            let mut batch = InvalidationBatch::new(pending_full);
            pending_full = false;
            batch.push(first, &mut last_sequence);
            let deadline = tokio::time::sleep(INVALIDATION_BATCH_WINDOW);
            tokio::pin!(deadline);
            while batch.event_count < MAX_INVALIDATION_BATCH_EVENTS {
                tokio::select! {
                    () = &mut deadline => break,
                    received = invalidations.recv() => match received {
                        Ok(invalidation) => batch.push(invalidation, &mut last_sequence),
                        Err(RecvError::Lagged(_)) => batch.full = true,
                        Err(RecvError::Closed) => break,
                    },
                }
            }

            let Some(account_id) = app.state::<DesktopState>().event_account_id() else {
                continue;
            };
            let Some(prepared) = batch.prepare_for(account_id) else {
                continue;
            };
            let Some(revision) = app
                .state::<DesktopState>()
                .apply_state_invalidation(account_id, prepared.refresh_network)
                .await
            else {
                continue;
            };
            emit(
                &app,
                AppInvalidatedEvent {
                    revision,
                    account_id: Some(encode_id(account_id.as_bytes())),
                    session_id: app.state::<DesktopState>().event_session_id(),
                    full: prepared.full,
                    scopes: prepared.scopes,
                },
            );
        }
    });
}

pub(crate) fn emit_full(app: &AppHandle, revision: u64) {
    let state = app.state::<DesktopState>();
    emit(
        app,
        AppInvalidatedEvent {
            revision,
            account_id: state
                .event_account_id()
                .map(|account_id| encode_id(account_id.as_bytes())),
            session_id: state.event_session_id(),
            full: true,
            scopes: Vec::new(),
        },
    );
}

fn emit(app: &AppHandle, event: AppInvalidatedEvent) {
    let _ = app.emit(STATE_CHANGED_EVENT, event);
}

#[derive(Default)]
struct InvalidationBatch {
    event_count: usize,
    full: bool,
    invalidations: Vec<StateInvalidation>,
}

impl InvalidationBatch {
    fn new(full: bool) -> Self {
        Self {
            full,
            ..Self::default()
        }
    }

    fn push(&mut self, invalidation: StateInvalidation, last_sequence: &mut Option<u64>) {
        if last_sequence.is_some_and(|last| last.checked_add(1) != Some(invalidation.sequence)) {
            self.full = true;
        }
        *last_sequence = Some(invalidation.sequence);
        self.event_count += 1;
        self.invalidations.push(invalidation);
    }

    fn prepare_for(self, account_id: AccountId) -> Option<PreparedInvalidation> {
        let mut scopes = BTreeSet::new();
        let mut matched = false;
        let mut full = self.full;
        let mut refresh_network = full;
        for invalidation in self
            .invalidations
            .into_iter()
            .filter(|invalidation| invalidation.account_id == account_id)
        {
            matched = true;
            for scope in invalidation.scopes.as_ref() {
                refresh_network |= matches!(scope, StateInvalidationScope::NetworkRoutes);
                scopes.insert(map_scope(*scope));
            }
        }
        if !matched && !full {
            return None;
        }
        if scopes.len() > MAX_TAURI_INVALIDATION_SCOPES {
            full = true;
            refresh_network = true;
            scopes.clear();
        }
        Some(PreparedInvalidation {
            full,
            refresh_network,
            scopes: scopes.into_iter().collect(),
        })
    }
}

struct PreparedInvalidation {
    full: bool,
    refresh_network: bool,
    scopes: Vec<InvalidationScope>,
}

fn map_scope(scope: StateInvalidationScope) -> InvalidationScope {
    match scope {
        StateInvalidationScope::AccountProjection | StateInvalidationScope::NetworkRoutes => {
            InvalidationScope::Account
        }
        StateInvalidationScope::Conversation { peer_account_id } => {
            InvalidationScope::Conversation {
                peer_account_id: encode_id(peer_account_id.as_bytes()),
            }
        }
        StateInvalidationScope::Activity => InvalidationScope::Activity,
        StateInvalidationScope::Delivery {
            peer_account_id,
            delivery_id,
        } => InvalidationScope::Delivery {
            peer_account_id: encode_id(peer_account_id.as_bytes()),
            delivery_id: encode_id(delivery_id.as_bytes()),
        },
        StateInvalidationScope::SpaceList => InvalidationScope::SpaceList,
        StateInvalidationScope::Space { room_id } => InvalidationScope::Space {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        } => InvalidationScope::SpaceChannel {
            space_id: encode_id(room_id.as_bytes()),
            channel_id: encode_id(channel_id.as_bytes()),
        },
        StateInvalidationScope::SpaceAuthority { room_id } => InvalidationScope::Space {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceAntiEntropy { room_id } => InvalidationScope::Space {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceDocumentAntiEntropy { room_id, .. } => {
            InvalidationScope::Space {
                space_id: encode_id(room_id.as_bytes()),
            }
        }
        StateInvalidationScope::SpaceDocumentContent { room_id, .. } => InvalidationScope::Space {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceLiveOutbox { room_id } => InvalidationScope::Space {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceLifecycle { room_id } => InvalidationScope::SpaceLifecycle {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceJoinRequests { room_id } => {
            InvalidationScope::SpaceJoinRequests {
                space_id: encode_id(room_id.as_bytes()),
            }
        }
        StateInvalidationScope::SpaceRuntime { room_id } => InvalidationScope::SpaceRuntime {
            space_id: encode_id(room_id.as_bytes()),
        },
    }
}

#[cfg(test)]
mod tests {
    use hub_app::BoundedInvalidationScopes;
    use hub_core::ids::{
        DeliveryId, DeviceId, IrohEndpointId, RoomChannelId, RoomDocumentId, RoomId,
    };

    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; AccountId::BYTE_LEN])
    }

    fn event(
        sequence: u64,
        account_id: AccountId,
        scopes: impl IntoIterator<Item = StateInvalidationScope>,
    ) -> StateInvalidation {
        StateInvalidation {
            sequence,
            account_id,
            scopes: BoundedInvalidationScopes::try_from_scopes(scopes).unwrap(),
        }
    }

    #[test]
    fn batch_deduplicates_scopes_and_classifies_network_refresh() {
        let account_id = account(1);
        let peer_account_id = account(2);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                account_id,
                [
                    StateInvalidationScope::AccountProjection,
                    StateInvalidationScope::Conversation { peer_account_id },
                ],
            ),
            &mut last_sequence,
        );
        batch.push(
            event(
                2,
                account_id,
                [
                    StateInvalidationScope::NetworkRoutes,
                    StateInvalidationScope::Conversation { peer_account_id },
                ],
            ),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(account_id).unwrap();
        assert!(!prepared.full);
        assert!(prepared.refresh_network);
        assert_eq!(
            prepared.scopes,
            [
                InvalidationScope::Account,
                InvalidationScope::Conversation {
                    peer_account_id: encode_id(peer_account_id.as_bytes()),
                },
            ]
        );
    }

    #[test]
    fn sequence_gap_becomes_full_and_previous_account_scopes_are_discarded() {
        let previous = account(3);
        let current = account(4);
        let mut last_sequence = Some(4);
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(6, previous, [StateInvalidationScope::Activity]),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(current).unwrap();
        assert!(prepared.full);
        assert!(prepared.refresh_network);
        assert!(prepared.scopes.is_empty());
    }

    #[test]
    fn profile_only_batch_does_not_refresh_network() {
        let account_id = account(5);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(1, account_id, [StateInvalidationScope::AccountProjection]),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(account_id).unwrap();
        assert!(!prepared.refresh_network);
        assert_eq!(prepared.scopes, [InvalidationScope::Account]);
    }

    #[test]
    fn exact_document_anti_entropy_invalidates_only_its_space_projection() {
        let room_id = RoomId::from_bytes([12; RoomId::BYTE_LEN]);
        assert_eq!(
            map_scope(StateInvalidationScope::SpaceDocumentAntiEntropy {
                room_id,
                document_id: RoomDocumentId::from_bytes([13; RoomDocumentId::BYTE_LEN]),
                provider_account_id: account(14),
                provider_device_id: DeviceId::from_bytes([15; DeviceId::BYTE_LEN]),
                provider_device_generation: 1,
                provider_endpoint_id: IrohEndpointId::from_bytes([16; IrohEndpointId::BYTE_LEN]),
            }),
            InvalidationScope::Space {
                space_id: encode_id(room_id.as_bytes()),
            }
        );
    }

    #[test]
    fn previous_account_event_without_loss_is_rejected() {
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(1, account(6), [StateInvalidationScope::Activity]),
            &mut last_sequence,
        );
        assert!(batch.prepare_for(account(7)).is_none());
    }

    #[test]
    fn event_dto_contains_only_revision_account_full_and_scoped_ids() {
        let account_id = account(7);
        let peer_account_id = account(8);
        let delivery_id = DeliveryId::from_bytes([9; DeliveryId::BYTE_LEN]);
        let room_id = RoomId::from_bytes([10; RoomId::BYTE_LEN]);
        let channel_id = RoomChannelId::from_bytes([11; RoomChannelId::BYTE_LEN]);
        let encoded = serde_json::to_value(AppInvalidatedEvent {
            revision: 12,
            account_id: Some(encode_id(account_id.as_bytes())),
            session_id: 13,
            full: false,
            scopes: vec![
                InvalidationScope::Delivery {
                    peer_account_id: encode_id(peer_account_id.as_bytes()),
                    delivery_id: encode_id(delivery_id.as_bytes()),
                },
                InvalidationScope::SpaceChannel {
                    space_id: encode_id(room_id.as_bytes()),
                    channel_id: encode_id(channel_id.as_bytes()),
                },
            ],
        })
        .unwrap();

        assert_eq!(
            encoded,
            serde_json::json!({
                "revision": 12,
                "accountId": encode_id(account_id.as_bytes()),
                "sessionId": 13,
                "full": false,
                "scopes": [
                    {
                        "kind": "delivery",
                        "peerAccountId": encode_id(peer_account_id.as_bytes()),
                        "deliveryId": encode_id(delivery_id.as_bytes()),
                    },
                    {
                        "kind": "spaceChannel",
                        "spaceId": encode_id(room_id.as_bytes()),
                        "channelId": encode_id(channel_id.as_bytes()),
                    },
                ],
            })
        );
    }

    #[test]
    fn pre_account_full_event_uses_session_binding_without_fabricating_account() {
        let encoded = serde_json::to_value(AppInvalidatedEvent {
            revision: 2,
            account_id: None,
            session_id: 3,
            full: true,
            scopes: Vec::new(),
        })
        .unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "revision": 2,
                "accountId": null,
                "sessionId": 3,
                "full": true,
                "scopes": [],
            })
        );
    }
}

use std::{collections::BTreeMap, sync::Mutex};

use hub_core::ids::{
    AccountId, DeliveryId, DeviceId, IrohEndpointId, RoomChannelId, RoomDocumentId, RoomId,
};
use tokio::sync::broadcast;

pub const MAX_STATE_INVALIDATION_SCOPES: usize = 16;
pub(crate) const STATE_INVALIDATION_BROADCAST_CAPACITY: usize = 64;
pub(crate) const ROOM_LIVE_HEAD_REANNOUNCE_BROADCAST_CAPACITY: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RoomLiveHeadReannounceWake {
    pub(crate) local_account_id: AccountId,
    pub(crate) room_id: RoomId,
    pub(crate) document_id: RoomDocumentId,
    pub(crate) origin: RoomLiveHeadReannounceOrigin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoomLiveHeadReannounceOrigin {
    LocalAuthoring,
    Remote(IrohEndpointId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateInvalidationScope {
    AccountProjection,
    NetworkRoutes,
    Conversation {
        peer_account_id: AccountId,
    },
    Activity,
    Delivery {
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
    },
    SpaceList,
    Space {
        room_id: RoomId,
    },
    SpaceChannel {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    SpaceAuthority {
        room_id: RoomId,
    },
    SpaceJoinRequests {
        room_id: RoomId,
    },
    SpaceAntiEntropy {
        room_id: RoomId,
    },
    SpaceDocumentAntiEntropy {
        room_id: RoomId,
        document_id: RoomDocumentId,
        provider_account_id: AccountId,
        provider_device_id: DeviceId,
        provider_device_generation: u32,
        provider_endpoint_id: IrohEndpointId,
    },
    SpaceDocumentContent {
        room_id: RoomId,
        document_id: RoomDocumentId,
    },
    SpaceLiveOutbox {
        room_id: RoomId,
    },
    SpaceLifecycle {
        room_id: RoomId,
    },
    SpaceRuntime {
        room_id: RoomId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundedInvalidationScopes(Vec<StateInvalidationScope>);

impl BoundedInvalidationScopes {
    pub fn try_from_scopes(
        scopes: impl IntoIterator<Item = StateInvalidationScope>,
    ) -> Result<Self, StateInvalidationPublishError> {
        let mut scopes = scopes.into_iter().collect::<Vec<_>>();
        scopes.sort_unstable();
        scopes.dedup();
        if scopes.is_empty() {
            return Err(StateInvalidationPublishError::EmptyScopes);
        }
        if scopes.len() > MAX_STATE_INVALIDATION_SCOPES {
            return Err(StateInvalidationPublishError::TooManyScopes {
                maximum: MAX_STATE_INVALIDATION_SCOPES,
                actual: scopes.len(),
            });
        }
        Ok(Self(scopes))
    }

    #[must_use]
    pub fn as_slice(&self) -> &[StateInvalidationScope] {
        &self.0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl AsRef<[StateInvalidationScope]> for BoundedInvalidationScopes {
    fn as_ref(&self) -> &[StateInvalidationScope] {
        self.as_slice()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateInvalidation {
    pub sequence: u64,
    pub account_id: AccountId,
    pub scopes: BoundedInvalidationScopes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StateInvalidationPublishError {
    #[error("state invalidation scope set cannot be empty")]
    EmptyScopes,
    #[error("state invalidation scope count {actual} exceeds maximum {maximum}")]
    TooManyScopes { maximum: usize, actual: usize },
    #[error("state invalidation sequence is exhausted")]
    SequenceExhausted,
    #[error("state invalidation publisher is unavailable")]
    Unavailable,
}

pub(crate) struct StateInvalidationPublisher {
    state: Mutex<StateInvalidationPublisherState>,
    sender: broadcast::Sender<StateInvalidation>,
    room_live_head_reannounce_sender: broadcast::Sender<RoomLiveHeadReannounceWake>,
}

#[derive(Default)]
struct StateInvalidationPublisherState {
    sequence: u64,
    room_authority_generations: BTreeMap<RoomId, u64>,
}

impl StateInvalidationPublisher {
    pub(crate) fn new() -> Self {
        let (sender, _) = broadcast::channel(STATE_INVALIDATION_BROADCAST_CAPACITY);
        let (room_live_head_reannounce_sender, _) =
            broadcast::channel(ROOM_LIVE_HEAD_REANNOUNCE_BROADCAST_CAPACITY);
        Self {
            state: Mutex::new(StateInvalidationPublisherState::default()),
            sender,
            room_live_head_reannounce_sender,
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<StateInvalidation> {
        self.sender.subscribe()
    }

    pub(crate) fn subscribe_room_live_head_reannouncements(
        &self,
    ) -> broadcast::Receiver<RoomLiveHeadReannounceWake> {
        self.room_live_head_reannounce_sender.subscribe()
    }

    pub(crate) fn publish_room_live_head_reannouncement(&self, wake: RoomLiveHeadReannounceWake) {
        let _ = self.room_live_head_reannounce_sender.send(wake);
    }

    pub(crate) fn current_room_authority_generation(
        &self,
        room_id: RoomId,
    ) -> Result<u64, StateInvalidationPublishError> {
        self.state
            .lock()
            .map(|state| {
                state
                    .room_authority_generations
                    .get(&room_id)
                    .copied()
                    .unwrap_or(0)
            })
            .map_err(|_| StateInvalidationPublishError::Unavailable)
    }

    pub(crate) fn publish(
        &self,
        account_id: AccountId,
        scopes: impl IntoIterator<Item = StateInvalidationScope>,
    ) -> Result<StateInvalidation, StateInvalidationPublishError> {
        let scopes = BoundedInvalidationScopes::try_from_scopes(scopes)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| StateInvalidationPublishError::Unavailable)?;
        let sequence = state
            .sequence
            .checked_add(1)
            .ok_or(StateInvalidationPublishError::SequenceExhausted)?;
        let authority_generations = scopes
            .as_slice()
            .iter()
            .filter_map(|scope| match scope {
                StateInvalidationScope::SpaceAuthority { room_id } => Some(*room_id),
                _ => None,
            })
            .map(|room_id| {
                state
                    .room_authority_generations
                    .get(&room_id)
                    .copied()
                    .unwrap_or(0)
                    .checked_add(1)
                    .map(|generation| (room_id, generation))
                    .ok_or(StateInvalidationPublishError::SequenceExhausted)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let event = StateInvalidation {
            sequence,
            account_id,
            scopes,
        };
        state.sequence = sequence;
        for (room_id, generation) in authority_generations {
            state.room_authority_generations.insert(room_id, generation);
        }
        let _ = self.sender.send(event.clone());
        Ok(event)
    }
}

impl crate::HubApp {
    pub(crate) fn subscribe_room_live_head_reannouncements(
        &self,
    ) -> broadcast::Receiver<RoomLiveHeadReannounceWake> {
        self.state_invalidations
            .subscribe_room_live_head_reannouncements()
    }

    pub(crate) fn publish_room_live_head_reannouncement(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        document_id: RoomDocumentId,
        origin_endpoint_id: IrohEndpointId,
    ) {
        self.state_invalidations
            .publish_room_live_head_reannouncement(RoomLiveHeadReannounceWake {
                local_account_id,
                room_id,
                document_id,
                origin: RoomLiveHeadReannounceOrigin::Remote(origin_endpoint_id),
            });
    }

    pub(crate) fn publish_locally_authored_room_live_head(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        document_id: RoomDocumentId,
    ) {
        self.state_invalidations
            .publish_room_live_head_reannouncement(RoomLiveHeadReannounceWake {
                local_account_id,
                room_id,
                document_id,
                origin: RoomLiveHeadReannounceOrigin::LocalAuthoring,
            });
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::broadcast::error::TryRecvError;

    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; AccountId::BYTE_LEN])
    }

    #[test]
    fn scopes_are_sorted_and_deduplicated() {
        let scopes = BoundedInvalidationScopes::try_from_scopes([
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::NetworkRoutes,
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::NetworkRoutes,
            StateInvalidationScope::Activity,
        ])
        .unwrap();

        assert_eq!(
            scopes.as_slice(),
            [
                StateInvalidationScope::AccountProjection,
                StateInvalidationScope::NetworkRoutes,
                StateInvalidationScope::Activity,
                StateInvalidationScope::SpaceList,
            ]
        );
    }

    #[test]
    fn scope_set_rejects_empty_and_more_than_sixteen_unique_scopes() {
        assert_eq!(
            BoundedInvalidationScopes::try_from_scopes([]),
            Err(StateInvalidationPublishError::EmptyScopes)
        );
        let too_many =
            (0..=MAX_STATE_INVALIDATION_SCOPES).map(|index| StateInvalidationScope::Conversation {
                peer_account_id: account(index as u8),
            });
        assert_eq!(
            BoundedInvalidationScopes::try_from_scopes(too_many),
            Err(StateInvalidationPublishError::TooManyScopes {
                maximum: MAX_STATE_INVALIDATION_SCOPES,
                actual: MAX_STATE_INVALIDATION_SCOPES + 1,
            })
        );
    }

    #[test]
    fn duplicate_input_above_limit_is_accepted_when_unique_set_is_bounded() {
        let repeated = std::iter::repeat_n(
            StateInvalidationScope::AccountProjection,
            MAX_STATE_INVALIDATION_SCOPES + 1,
        );
        let scopes = BoundedInvalidationScopes::try_from_scopes(repeated).unwrap();
        assert_eq!(
            scopes.as_slice(),
            [StateInvalidationScope::AccountProjection]
        );
    }

    #[test]
    fn publication_without_subscribers_succeeds_and_advances_sequence() {
        let publisher = StateInvalidationPublisher::new();
        let first = publisher
            .publish(account(1), [StateInvalidationScope::AccountProjection])
            .unwrap();
        assert_eq!(first.sequence, 1);

        let mut receiver = publisher.subscribe();
        let second = publisher
            .publish(account(1), [StateInvalidationScope::NetworkRoutes])
            .unwrap();
        assert_eq!(second.sequence, 2);
        assert_eq!(receiver.try_recv().unwrap(), second);
    }

    #[test]
    fn publication_sequence_is_monotonic_and_nonzero() {
        let publisher = StateInvalidationPublisher::new();
        let mut receiver = publisher.subscribe();
        for expected in 1..=3 {
            let event = publisher
                .publish(account(2), [StateInvalidationScope::Activity])
                .unwrap();
            assert_eq!(event.sequence, expected);
            assert_ne!(event.sequence, 0);
            assert_eq!(receiver.try_recv().unwrap(), event);
        }
    }

    #[test]
    fn head_reannouncement_wake_preserves_exact_authenticated_origin() {
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let mut receiver = app.subscribe_room_live_head_reannouncements();
        let local_account_id = account(21);
        let room_id = RoomId::from_bytes([22; RoomId::BYTE_LEN]);
        let document_id = RoomDocumentId::from_bytes([23; RoomDocumentId::BYTE_LEN]);
        let origin_endpoint_id = IrohEndpointId::from_bytes([24; IrohEndpointId::BYTE_LEN]);

        app.publish_room_live_head_reannouncement(
            local_account_id,
            room_id,
            document_id,
            origin_endpoint_id,
        );

        assert_eq!(
            receiver.try_recv().unwrap(),
            RoomLiveHeadReannounceWake {
                local_account_id,
                room_id,
                document_id,
                origin: RoomLiveHeadReannounceOrigin::Remote(origin_endpoint_id),
            }
        );
    }

    #[test]
    fn room_authority_generation_tracks_only_exact_room_mutations() {
        let publisher = StateInvalidationPublisher::new();
        let room_id = RoomId::from_bytes([4; RoomId::BYTE_LEN]);
        let other_room_id = RoomId::from_bytes([5; RoomId::BYTE_LEN]);
        assert_eq!(publisher.current_room_authority_generation(room_id), Ok(0));

        publisher
            .publish(account(3), [StateInvalidationScope::Activity])
            .unwrap();
        assert_eq!(publisher.current_room_authority_generation(room_id), Ok(0));
        publisher
            .publish(
                account(3),
                [StateInvalidationScope::SpaceAntiEntropy { room_id }],
            )
            .unwrap();
        assert_eq!(publisher.current_room_authority_generation(room_id), Ok(0));
        publisher
            .publish(
                account(3),
                [StateInvalidationScope::SpaceAuthority { room_id }],
            )
            .unwrap();

        assert_eq!(publisher.current_room_authority_generation(room_id), Ok(1));
        assert_eq!(
            publisher.current_room_authority_generation(other_room_id),
            Ok(0)
        );
    }

    #[test]
    fn join_request_change_has_one_exact_scope() {
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let mut receiver = app.subscribe_state_invalidations();
        let account_id = account(5);
        let room_id = RoomId::from_bytes([6; RoomId::BYTE_LEN]);

        app.publish_room_invalidation(
            account_id,
            crate::RoomInvalidation::JoinRequests { room_id },
        );

        assert_eq!(
            receiver.try_recv().unwrap().scopes.as_slice(),
            [StateInvalidationScope::SpaceJoinRequests { room_id }]
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn invalid_scope_set_and_sequence_overflow_do_not_send() {
        let publisher = StateInvalidationPublisher::new();
        let mut receiver = publisher.subscribe();
        assert_eq!(
            publisher.publish(account(3), []),
            Err(StateInvalidationPublishError::EmptyScopes)
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));

        publisher.state.lock().unwrap().sequence = u64::MAX;
        assert_eq!(
            publisher.publish(account(3), [StateInvalidationScope::Activity]),
            Err(StateInvalidationPublishError::SequenceExhausted)
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn receiver_detects_lag_after_capacity_is_exceeded() {
        let publisher = StateInvalidationPublisher::new();
        let mut receiver = publisher.subscribe();
        for _ in 0..=STATE_INVALIDATION_BROADCAST_CAPACITY {
            publisher
                .publish(account(3), [StateInvalidationScope::Activity])
                .unwrap();
        }

        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Lagged(1))));
    }

    #[test]
    fn room_core_recovery_includes_lifecycle_with_bounded_channel_chunks() {
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let mut receiver = app.subscribe_state_invalidations();
        let account_id = account(4);
        let room_id = RoomId::from_bytes([5; RoomId::BYTE_LEN]);
        let channels = (0_u8..14)
            .map(|marker| RoomChannelId::from_bytes([marker; RoomChannelId::BYTE_LEN]))
            .collect::<Vec<_>>();

        app.publish_room_recovery_invalidations(account_id, room_id, true, true, channels);

        let first = receiver.try_recv().unwrap();
        assert_eq!(first.scopes.len(), MAX_STATE_INVALIDATION_SCOPES);
        assert!(
            first
                .scopes
                .as_slice()
                .contains(&StateInvalidationScope::SpaceLifecycle { room_id },)
        );
        let second = receiver.try_recv().unwrap();
        assert_eq!(
            second.scopes.as_slice(),
            [
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id: RoomChannelId::from_bytes([12; RoomChannelId::BYTE_LEN]),
                },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id: RoomChannelId::from_bytes([13; RoomChannelId::BYTE_LEN]),
                },
                StateInvalidationScope::SpaceAuthority { room_id },
            ],
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn room_delivery_change_invalidates_lifecycle_and_activity() {
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let mut receiver = app.subscribe_state_invalidations();
        let account_id = account(6);
        let room_id = RoomId::from_bytes([7; RoomId::BYTE_LEN]);

        app.publish_room_invalidation(
            account_id,
            crate::RoomInvalidation::LifecycleDelivery { room_id },
        );

        assert_eq!(
            receiver.try_recv().unwrap().scopes.as_slice(),
            [
                StateInvalidationScope::Activity,
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceLifecycle { room_id },
            ],
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn live_channel_change_has_an_exact_outbox_wake_scope() {
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let mut receiver = app.subscribe_state_invalidations();
        let account_id = account(8);
        let room_id = RoomId::from_bytes([9; RoomId::BYTE_LEN]);
        let channel_id = RoomChannelId::from_bytes([10; RoomChannelId::BYTE_LEN]);

        app.publish_room_invalidation(
            account_id,
            crate::RoomInvalidation::LiveChannel {
                room_id,
                channel_id,
            },
        );

        assert_eq!(
            receiver.try_recv().unwrap().scopes.as_slice(),
            [
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceAuthority { room_id },
                StateInvalidationScope::SpaceLiveOutbox { room_id },
            ]
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn content_document_change_has_ui_and_lifecycle_content_scopes_only() {
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let mut receiver = app.subscribe_state_invalidations();
        let account_id = account(14);
        let room_id = RoomId::from_bytes([15; RoomId::BYTE_LEN]);
        let channel_id = RoomChannelId::from_bytes([16; RoomChannelId::BYTE_LEN]);
        let document_id = RoomDocumentId::from_bytes([17; RoomDocumentId::BYTE_LEN]);

        app.publish_room_invalidation(
            account_id,
            crate::RoomInvalidation::ContentDocument {
                room_id,
                channel_id,
                document_id,
            },
        );

        assert_eq!(
            receiver.try_recv().unwrap().scopes.as_slice(),
            [
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceDocumentContent {
                    room_id,
                    document_id,
                },
            ]
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn authority_and_live_outbox_changes_have_disjoint_exact_scopes() {
        let directory = tempfile::tempdir().unwrap();
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let mut receiver = app.subscribe_state_invalidations();
        let account_id = account(11);
        let room_id = RoomId::from_bytes([12; RoomId::BYTE_LEN]);
        let channel_id = RoomChannelId::from_bytes([13; RoomChannelId::BYTE_LEN]);

        app.publish_room_invalidation(
            account_id,
            crate::RoomInvalidation::AuthorityChannel {
                room_id,
                channel_id,
            },
        );
        assert_eq!(
            receiver.try_recv().unwrap().scopes.as_slice(),
            [
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceAuthority { room_id },
            ]
        );

        app.publish_room_invalidation(
            account_id,
            crate::RoomInvalidation::LiveOutbox {
                room_id,
                channel_id,
            },
        );
        assert_eq!(
            receiver.try_recv().unwrap().scopes.as_slice(),
            [
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceLiveOutbox { room_id },
            ]
        );
    }
}

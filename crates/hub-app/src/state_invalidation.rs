use std::sync::Mutex;

use hub_core::ids::{AccountId, DeliveryId, DeviceId, RoomChannelId, RoomId, RoomOperationId};
use tokio::sync::broadcast;

pub const MAX_STATE_INVALIDATION_SCOPES: usize = 16;
/// How many invalidations a receiver may fall behind before it lags (MC3
/// F1-b): the desktop answers a lag with a full refresh of everything it
/// shows, so a burst of admissions and the reads they wake must fit.
pub(crate) const STATE_INVALIDATION_BROADCAST_CAPACITY: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateInvalidationScope {
    AccountProjection,
    ProfilePhoto {
        account_id: AccountId,
    },
    DmHistory,
    /// #182: this device's request to, or a friend's request from, one conversation changed.
    DmHistoryShare {
        peer_account_id: AccountId,
    },
    DmHistoryPeerReady {
        device_id: DeviceId,
        device_generation: u32,
    },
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
    /// A dashboard change whose affected Spaces are unknown (directory/full repair).
    SpacesDashboard,
    /// A dashboard summary changed without requiring message/member/role reloads.
    SpaceDashboard {
        room_id: RoomId,
    },
    Space {
        room_id: RoomId,
    },
    /// B4: `account_id` joined, left, was removed, banned, unbanned or purged in the Space; the
    /// member list patches that one member instead of reloading the Space.
    SpaceMember {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// B4: the Space's roles, their permissions or who holds them changed.
    SpaceRoles {
        room_id: RoomId,
    },
    /// B4: the Space's channels or categories changed: created, updated, deleted, placed, or
    /// who may read or write them.
    SpaceChannels {
        room_id: RoomId,
    },
    /// B4: the Space's moderation settings changed: the word filter, slow mode, the new-member
    /// wait, or a held message's approval.
    SpaceModeration {
        room_id: RoomId,
    },
    SpaceReports {
        room_id: RoomId,
    },
    SpaceChannel {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    /// B5: beside the channel's `SpaceChannel` in the same invalidation: what changed there
    /// includes a new mention of the local account, so a notification watcher reads only those
    /// channels.
    SpaceChannelMention {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    /// docs/design/threads.md: a message of another account arrived in the
    /// thread `thread` names, which the local account follows or the message
    /// mentions it: what the followed-thread notification watcher reads.
    SpaceThreadActivity {
        room_id: RoomId,
        channel_id: RoomChannelId,
        thread: RoomOperationId,
        mention: bool,
    },
    /// Plan slice S44e: who of the Space's members is online, or an offline
    /// member's last seen, changed; at most once per second per Space.
    SpacePresence {
        room_id: RoomId,
    },
    /// G7-01: the card (name, photo) the member `account_id` shows in the Space `room_id`
    /// changed, or its photo arrived here; its membership and roles did not. The member list
    /// patches that one row instead of reloading the Space.
    SpaceMemberProfile {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// #37: whether this device's clock is off enough to tell its user changed
    /// (`HubApp::message_clock_notice`).
    MessageClock,
    /// What this device keeps as a Space mirror changed: the bytes it holds for a mirrored
    /// Space, or whether a nearly full disk paused its fetches
    /// (`ScopedRoomUseCases::mirror_status`).
    Mirror,
    /// #53: a backup buddy's possession check or a held copy changed. The desktop shows it as
    /// an account change, but backup production does not run again on it.
    BackupBuddies,
    /// A contact's profile card (name, about, photo reference) changed in the local cache. The
    /// desktop shows it as an account change; sibling account sync does not wake on it (ACC-3).
    ContactProfiles,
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
}

#[derive(Default)]
struct StateInvalidationPublisherState {
    sequence: u64,
}

impl StateInvalidationPublisher {
    pub(crate) fn new() -> Self {
        let (sender, _) = broadcast::channel(STATE_INVALIDATION_BROADCAST_CAPACITY);
        Self {
            state: Mutex::new(StateInvalidationPublisherState::default()),
            sender,
        }
    }

    pub(crate) fn current_sequence(&self) -> Option<u64> {
        self.state
            .lock()
            .ok()
            .map(|state| state.sequence)
            .filter(|sequence| *sequence < u64::MAX)
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<StateInvalidation> {
        self.sender.subscribe()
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
        let event = StateInvalidation {
            sequence,
            account_id,
            scopes,
        };
        state.sequence = sequence;
        let _ = self.sender.send(event.clone());
        tracing::info!(
            target: "hub_latency",
            seq = sequence,
            scopes = %crate::latency_trace::Scopes(event.scopes.as_slice()),
            "inval.published"
        );
        Ok(event)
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
}

//! Device-local explicit notification preferences for B2 session scheduling.
//! The desktop retains persistence. This bounded native mirror derives defaults
//! from native membership metadata, and never accepts frontend counts or ranks.
use crate::HubApp;
use hub_core::ids::{RoomChannelId, RoomId};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, PoisonError},
};

pub const MAX_SCOPED_SESSION_PRIORITY_CHOICES: usize = 256;
pub const MAX_SCOPED_SESSION_PRIORITY_SPACE_MUTES: usize = 256;
pub const MAX_SCOPED_SESSION_PRIORITY_CHANNEL_MUTES: usize = 512;
pub(crate) const LARGE_SPACE_NOTIFICATION_MEMBERS: usize = 100;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedSessionNotificationLevel {
    All,
    Mentions,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSessionPriorityChoice {
    pub space_id: RoomId,
    pub level: ScopedSessionNotificationLevel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSessionPriorityChoiceDelta {
    pub space_id: RoomId,
    pub level: Option<ScopedSessionNotificationLevel>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSessionPriorityChannel {
    pub space_id: RoomId,
    pub channel_id: RoomChannelId,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSessionPrioritySpaceMute {
    pub space_id: RoomId,
    pub muted: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSessionPriorityChannelMute {
    pub space_id: RoomId,
    pub channel_id: RoomChannelId,
    pub muted: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedSessionPriorityUpdate {
    Snapshot {
        choices: Vec<ScopedSessionPriorityChoice>,
        muted_spaces: Vec<RoomId>,
        muted_channels: Vec<ScopedSessionPriorityChannel>,
    },
    Delta {
        choices: Vec<ScopedSessionPriorityChoiceDelta>,
        muted_spaces: Vec<ScopedSessionPrioritySpaceMute>,
        muted_channels: Vec<ScopedSessionPriorityChannelMute>,
    },
}
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ScopedSessionPriorityError {
    #[error("invalid session-priority identifier")]
    InvalidId,
    #[error("duplicate session-priority identifier")]
    Duplicate,
    #[error("session-priority {collection} capacity exceeded ({limit})")]
    Capacity {
        collection: &'static str,
        limit: usize,
    },
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Preferences {
    choices: BTreeMap<RoomId, ScopedSessionNotificationLevel>,
    muted_spaces: BTreeSet<RoomId>,
    muted_channels: BTreeSet<(RoomId, RoomChannelId)>,
}
#[derive(Default)]
pub(crate) struct ScopedSessionPriorityStore(Mutex<Preferences>);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EffectiveSessionNotificationLevel {
    All,
    Mentions,
    Nothing,
}
fn capacity(
    size: usize,
    limit: usize,
    collection: &'static str,
) -> Result<(), ScopedSessionPriorityError> {
    if size > limit {
        Err(ScopedSessionPriorityError::Capacity { collection, limit })
    } else {
        Ok(())
    }
}
fn nonzero(bytes: &[u8]) -> Result<(), ScopedSessionPriorityError> {
    if bytes.iter().all(|byte| *byte == 0) {
        Err(ScopedSessionPriorityError::InvalidId)
    } else {
        Ok(())
    }
}
fn room_unique(
    seen: &mut BTreeSet<RoomId>,
    room: RoomId,
) -> Result<(), ScopedSessionPriorityError> {
    nonzero(room.as_bytes())?;
    if seen.insert(room) {
        Ok(())
    } else {
        Err(ScopedSessionPriorityError::Duplicate)
    }
}
fn channel_unique(
    seen: &mut BTreeSet<(RoomId, RoomChannelId)>,
    room: RoomId,
    channel: RoomChannelId,
) -> Result<(), ScopedSessionPriorityError> {
    nonzero(room.as_bytes())?;
    nonzero(channel.as_bytes())?;
    if seen.insert((room, channel)) {
        Ok(())
    } else {
        Err(ScopedSessionPriorityError::Duplicate)
    }
}
impl Preferences {
    fn validate_bounds(&self) -> Result<(), ScopedSessionPriorityError> {
        capacity(
            self.choices.len(),
            MAX_SCOPED_SESSION_PRIORITY_CHOICES,
            "choices",
        )?;
        capacity(
            self.muted_spaces.len(),
            MAX_SCOPED_SESSION_PRIORITY_SPACE_MUTES,
            "muted spaces",
        )?;
        capacity(
            self.muted_channels.len(),
            MAX_SCOPED_SESSION_PRIORITY_CHANNEL_MUTES,
            "muted channels",
        )
    }
    fn changed_rooms(&self, next: &Self) -> BTreeSet<RoomId> {
        let mut rooms = BTreeSet::new();
        for room in self.choices.keys().chain(next.choices.keys()) {
            if self.choices.get(room) != next.choices.get(room) {
                rooms.insert(*room);
            }
        }
        rooms.extend(
            self.muted_spaces
                .symmetric_difference(&next.muted_spaces)
                .copied(),
        );
        rooms.extend(
            self.muted_channels
                .symmetric_difference(&next.muted_channels)
                .map(|(room, _)| *room),
        );
        rooms
    }
}
impl ScopedSessionPriorityStore {
    /// Stage all collections before swapping. Rejected updates change nothing.
    pub(crate) fn update(
        &self,
        update: ScopedSessionPriorityUpdate,
    ) -> Result<BTreeSet<RoomId>, ScopedSessionPriorityError> {
        let mut current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = match &update {
            ScopedSessionPriorityUpdate::Snapshot { .. } => Preferences::default(),
            ScopedSessionPriorityUpdate::Delta { .. } => current.clone(),
        };
        let (mut choice_keys, mut space_keys, mut channel_keys) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        match update {
            ScopedSessionPriorityUpdate::Snapshot {
                choices,
                muted_spaces,
                muted_channels,
            } => {
                capacity(
                    choices.len(),
                    MAX_SCOPED_SESSION_PRIORITY_CHOICES,
                    "choices",
                )?;
                capacity(
                    muted_spaces.len(),
                    MAX_SCOPED_SESSION_PRIORITY_SPACE_MUTES,
                    "muted spaces",
                )?;
                capacity(
                    muted_channels.len(),
                    MAX_SCOPED_SESSION_PRIORITY_CHANNEL_MUTES,
                    "muted channels",
                )?;
                for choice in choices {
                    room_unique(&mut choice_keys, choice.space_id)?;
                    next.choices.insert(choice.space_id, choice.level);
                }
                for room in muted_spaces {
                    room_unique(&mut space_keys, room)?;
                    next.muted_spaces.insert(room);
                }
                for item in muted_channels {
                    channel_unique(&mut channel_keys, item.space_id, item.channel_id)?;
                    next.muted_channels.insert((item.space_id, item.channel_id));
                }
            }
            ScopedSessionPriorityUpdate::Delta {
                choices,
                muted_spaces,
                muted_channels,
            } => {
                capacity(
                    choices.len(),
                    MAX_SCOPED_SESSION_PRIORITY_CHOICES,
                    "choices",
                )?;
                capacity(
                    muted_spaces.len(),
                    MAX_SCOPED_SESSION_PRIORITY_SPACE_MUTES,
                    "muted spaces",
                )?;
                capacity(
                    muted_channels.len(),
                    MAX_SCOPED_SESSION_PRIORITY_CHANNEL_MUTES,
                    "muted channels",
                )?;
                for choice in choices {
                    room_unique(&mut choice_keys, choice.space_id)?;
                    match choice.level {
                        Some(level) => {
                            next.choices.insert(choice.space_id, level);
                        }
                        None => {
                            next.choices.remove(&choice.space_id);
                        }
                    }
                }
                for item in muted_spaces {
                    room_unique(&mut space_keys, item.space_id)?;
                    if item.muted {
                        next.muted_spaces.insert(item.space_id);
                    } else {
                        next.muted_spaces.remove(&item.space_id);
                    }
                }
                for item in muted_channels {
                    channel_unique(&mut channel_keys, item.space_id, item.channel_id)?;
                    if item.muted {
                        next.muted_channels.insert((item.space_id, item.channel_id));
                    } else {
                        next.muted_channels
                            .remove(&(item.space_id, item.channel_id));
                    }
                }
            }
        }
        next.validate_bounds()?;
        let changed = current.changed_rooms(&next);
        *current = next;
        Ok(changed)
    }
    pub(crate) fn notification_level(
        &self,
        room: RoomId,
        native_live_members: Option<usize>,
    ) -> EffectiveSessionNotificationLevel {
        let current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if current.muted_spaces.contains(&room) {
            return EffectiveSessionNotificationLevel::Nothing;
        }
        match current.choices.get(&room) {
            Some(ScopedSessionNotificationLevel::All) => EffectiveSessionNotificationLevel::All,
            Some(ScopedSessionNotificationLevel::Mentions) => {
                EffectiveSessionNotificationLevel::Mentions
            }
            None if native_live_members
                .is_some_and(|count| count >= LARGE_SPACE_NOTIFICATION_MEMBERS) =>
            {
                EffectiveSessionNotificationLevel::Mentions
            }
            None => EffectiveSessionNotificationLevel::All,
        }
    }
    pub(crate) fn channel_muted(&self, room: RoomId, channel: RoomChannelId) -> bool {
        let current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        current.muted_spaces.contains(&room) || current.muted_channels.contains(&(room, channel))
    }
}
impl HubApp {
    /// Native binding checks precede this local atomic update at the desktop boundary.
    /// Registry storage and the room-specific hint hook mount with the B2 runtime.
    pub fn update_scoped_session_priorities(
        &self,
        update: ScopedSessionPriorityUpdate,
    ) -> Result<(), ScopedSessionPriorityError> {
        let changed = self
            .scoped_room_runtime
            .session_priorities()
            .update(update)?;
        for room in changed {
            self.scoped_room_runtime
                .notify_session_priority_changed(room);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn room(value: u16) -> RoomId {
        let mut bytes = [1; 32];
        bytes[..2].copy_from_slice(&value.to_be_bytes());
        RoomId::from_bytes(bytes)
    }
    fn channel(value: u8) -> RoomChannelId {
        RoomChannelId::from_bytes([value; 32])
    }
    fn snapshot(choices: Vec<ScopedSessionPriorityChoice>) -> ScopedSessionPriorityUpdate {
        ScopedSessionPriorityUpdate::Snapshot {
            choices,
            muted_spaces: vec![],
            muted_channels: vec![],
        }
    }
    #[test]
    fn defaults_use_native_counts_and_explicit_overrides_and_mutes() {
        let store = ScopedSessionPriorityStore::default();
        assert_eq!(
            store.notification_level(room(1), None),
            EffectiveSessionNotificationLevel::All
        );
        assert_eq!(
            store.notification_level(room(1), Some(99)),
            EffectiveSessionNotificationLevel::All
        );
        assert_eq!(
            store.notification_level(room(1), Some(100)),
            EffectiveSessionNotificationLevel::Mentions
        );
        store
            .update(snapshot(vec![ScopedSessionPriorityChoice {
                space_id: room(1),
                level: ScopedSessionNotificationLevel::All,
            }]))
            .unwrap();
        assert_eq!(
            store.notification_level(room(1), Some(3_000)),
            EffectiveSessionNotificationLevel::All
        );
        store
            .update(ScopedSessionPriorityUpdate::Delta {
                choices: vec![],
                muted_spaces: vec![ScopedSessionPrioritySpaceMute {
                    space_id: room(1),
                    muted: true,
                }],
                muted_channels: vec![],
            })
            .unwrap();
        assert_eq!(
            store.notification_level(room(1), Some(3_000)),
            EffectiveSessionNotificationLevel::Nothing
        );
    }
    #[test]
    fn rejected_updates_leave_every_collection_unchanged() {
        let store = ScopedSessionPriorityStore::default();
        store
            .update(snapshot(vec![ScopedSessionPriorityChoice {
                space_id: room(1),
                level: ScopedSessionNotificationLevel::Mentions,
            }]))
            .unwrap();
        let before = store.0.lock().unwrap().clone();
        let error = store.update(ScopedSessionPriorityUpdate::Delta {
            choices: vec![ScopedSessionPriorityChoiceDelta {
                space_id: room(1),
                level: None,
            }],
            muted_spaces: vec![ScopedSessionPrioritySpaceMute {
                space_id: RoomId::from_bytes([0; 32]),
                muted: true,
            }],
            muted_channels: vec![],
        });
        assert_eq!(error, Err(ScopedSessionPriorityError::InvalidId));
        assert_eq!(*store.0.lock().unwrap(), before);
        assert_eq!(
            store.update(snapshot(vec![
                ScopedSessionPriorityChoice {
                    space_id: room(2),
                    level: ScopedSessionNotificationLevel::All
                };
                2
            ])),
            Err(ScopedSessionPriorityError::Duplicate)
        );
        assert_eq!(*store.0.lock().unwrap(), before);
    }
    #[test]
    fn union_capacity_failure_is_atomic_even_when_other_fields_would_remove() {
        let store = ScopedSessionPriorityStore::default();
        store
            .update(ScopedSessionPriorityUpdate::Snapshot {
                choices: (0..256)
                    .map(|index| ScopedSessionPriorityChoice {
                        space_id: room(index),
                        level: ScopedSessionNotificationLevel::All,
                    })
                    .collect(),
                muted_spaces: vec![room(1)],
                muted_channels: vec![],
            })
            .unwrap();
        let before = store.0.lock().unwrap().clone();
        assert!(matches!(
            store.update(ScopedSessionPriorityUpdate::Delta {
                choices: vec![ScopedSessionPriorityChoiceDelta {
                    space_id: room(300),
                    level: Some(ScopedSessionNotificationLevel::Mentions)
                }],
                muted_spaces: vec![ScopedSessionPrioritySpaceMute {
                    space_id: room(1),
                    muted: false
                }],
                muted_channels: vec![]
            }),
            Err(ScopedSessionPriorityError::Capacity {
                collection: "choices",
                limit: 256
            })
        ));
        assert_eq!(*store.0.lock().unwrap(), before);
    }
    #[test]
    fn snapshots_clear_old_preferences_deltas_remove_overrides_and_changes_are_room_specific() {
        let store = ScopedSessionPriorityStore::default();
        let changed = store
            .update(ScopedSessionPriorityUpdate::Snapshot {
                choices: vec![ScopedSessionPriorityChoice {
                    space_id: room(1),
                    level: ScopedSessionNotificationLevel::All,
                }],
                muted_spaces: vec![room(2)],
                muted_channels: vec![ScopedSessionPriorityChannel {
                    space_id: room(3),
                    channel_id: channel(3),
                }],
            })
            .unwrap();
        assert_eq!(changed, BTreeSet::from([room(1), room(2), room(3)]));
        assert!(store.channel_muted(room(3), channel(3)));
        let changed = store
            .update(ScopedSessionPriorityUpdate::Delta {
                choices: vec![ScopedSessionPriorityChoiceDelta {
                    space_id: room(1),
                    level: None,
                }],
                muted_spaces: vec![],
                muted_channels: vec![],
            })
            .unwrap();
        assert_eq!(changed, BTreeSet::from([room(1)]));
        assert_eq!(
            store.notification_level(room(1), Some(100)),
            EffectiveSessionNotificationLevel::Mentions
        );
        assert_eq!(
            store.update(snapshot(vec![])).unwrap(),
            BTreeSet::from([room(2), room(3)])
        );
        assert!(!store.channel_muted(room(3), channel(3)));
        assert!(store.update(snapshot(vec![])).unwrap().is_empty());
    }
    #[test]
    fn every_input_collection_has_its_own_bound_and_channel_ids_are_validated() {
        let store = ScopedSessionPriorityStore::default();
        let oversized_spaces = ScopedSessionPriorityUpdate::Snapshot {
            choices: vec![],
            muted_spaces: (0..257).map(room).collect(),
            muted_channels: vec![],
        };
        assert!(matches!(
            store.update(oversized_spaces),
            Err(ScopedSessionPriorityError::Capacity {
                collection: "muted spaces",
                limit: 256
            })
        ));
        let oversized_channels = ScopedSessionPriorityUpdate::Snapshot {
            choices: vec![],
            muted_spaces: vec![],
            muted_channels: (0..513)
                .map(|index| ScopedSessionPriorityChannel {
                    space_id: room(index),
                    channel_id: channel(1),
                })
                .collect(),
        };
        assert!(matches!(
            store.update(oversized_channels),
            Err(ScopedSessionPriorityError::Capacity {
                collection: "muted channels",
                limit: 512
            })
        ));
        assert_eq!(
            store.update(ScopedSessionPriorityUpdate::Snapshot {
                choices: vec![],
                muted_spaces: vec![],
                muted_channels: vec![ScopedSessionPriorityChannel {
                    space_id: room(1),
                    channel_id: RoomChannelId::from_bytes([0; 32])
                }]
            }),
            Err(ScopedSessionPriorityError::InvalidId)
        );
        assert_eq!(*store.0.lock().unwrap(), Preferences::default());
    }
}

use super::*;
use crate::StateInvalidationScope as Scope;
use hub_core::ids::RoomChannelId;
use hub_room::GovernanceState;
use hub_store::RoomScopedReadMarkerPosition;

const MAX_CHANNELS: usize = 4_096;
const MAX_BYTES: usize = 64 * 1024 * 1024;
struct Entry {
    ticket: Arc<()>,
    state: Arc<GovernanceState>,
    read: Option<RoomScopedReadMarkerPosition>,
    value: Option<ScopedDashboardChannel>,
    used: u64,
    bytes: usize,
}
#[derive(Default)]
pub(in crate::scoped_room) struct DashboardCache {
    entries: BTreeMap<(RoomId, RoomChannelId), Entry>,
    /// The last Space entry `spaces_dashboard_for` returned for each room,
    /// served again while the Space settles permissions.
    served: BTreeMap<RoomId, ScopedSpaceDashboard>,
    clock: u64,
    bytes: usize,
    #[cfg(test)]
    pub(in crate::scoped_room) activity_rows: usize,
    #[cfg(test)]
    pub(in crate::scoped_room) channel_builds: usize,
}
impl DashboardCache {
    /// Keeps the entry the last read returned for `room`, to serve again
    /// while the Space settles permissions.
    pub(in crate::scoped_room) fn serve(&mut self, room: RoomId, space: ScopedSpaceDashboard) {
        self.served.insert(room, space);
    }
    pub(in crate::scoped_room) fn served(&self, room: RoomId) -> Option<ScopedSpaceDashboard> {
        self.served.get(&room).cloned()
    }
    pub(in crate::scoped_room) fn forget_served(&mut self, room: RoomId) {
        self.served.remove(&room);
    }
    pub(in crate::scoped_room) fn lookup(
        &mut self,
        room: RoomId,
        channel: RoomChannelId,
        state: &Arc<GovernanceState>,
        read: Option<RoomScopedReadMarkerPosition>,
    ) -> (Arc<()>, Option<ScopedDashboardChannel>) {
        self.clock = self.clock.wrapping_add(1);
        let key = (room, channel);
        if let Some(entry) = self.entries.get_mut(&key)
            && Arc::ptr_eq(&entry.state, state)
            && entry.read == read
        {
            entry.used = self.clock;
            return (Arc::clone(&entry.ticket), entry.value.clone());
        }
        self.remove(key);
        if !self.entries.contains_key(&key)
            && self.entries.len() >= MAX_CHANNELS
            && let Some((&oldest, _)) = self.entries.iter().min_by_key(|(_, entry)| entry.used)
        {
            self.remove(oldest);
        }
        let ticket = Arc::new(());
        self.entries.insert(
            key,
            Entry {
                ticket: Arc::clone(&ticket),
                state: Arc::clone(state),
                read,
                value: None,
                used: self.clock,
                bytes: 0,
            },
        );
        (ticket, None)
    }
    pub(in crate::scoped_room) fn store(
        &mut self,
        room: RoomId,
        channel: RoomChannelId,
        ticket: Arc<()>,
        value: ScopedDashboardChannel,
    ) {
        // A source event, eviction or store replacement invalidates this identity ticket.
        let key = (room, channel);
        let Some(entry) = self
            .entries
            .get_mut(&key)
            .filter(|entry| Arc::ptr_eq(&entry.ticket, &ticket))
        else {
            return;
        };
        self.bytes = self.bytes.saturating_sub(entry.bytes);
        entry.bytes = 0;
        entry.value = None;
        let bytes = 1024
            + value.summary.name.as_str().len()
            + value
                .summary
                .topic
                .as_ref()
                .map_or(0, |topic| topic.as_str().len())
            + value.participants.capacity() * std::mem::size_of::<ScopedDashboardParticipant>()
            + value
                .participants
                .iter()
                .map(|participant| participant.display_name.as_ref().map_or(0, String::len))
                .sum::<usize>();
        if bytes > MAX_BYTES {
            return;
        }
        while self.bytes + bytes > MAX_BYTES {
            let Some((&oldest, _)) = self
                .entries
                .iter()
                .filter(|(other, _)| **other != key)
                .min_by_key(|(_, entry)| entry.used)
            else {
                return;
            };
            self.remove(oldest);
        }
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.bytes = bytes;
            entry.value = Some(value);
            self.bytes += bytes;
        }
    }
    fn remove(&mut self, key: (RoomId, RoomChannelId)) {
        if let Some(entry) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(entry.bytes);
        }
    }
    fn room_keys(&self, room: RoomId) -> Vec<(RoomId, RoomChannelId)> {
        self.entries
            .range(
                (room, RoomChannelId::from_bytes([0; 32]))
                    ..=(room, RoomChannelId::from_bytes([255; 32])),
            )
            .map(|(key, _)| *key)
            .collect()
    }
    pub(crate) fn invalidate(&mut self, scopes: &[Scope]) {
        let named = scopes.iter().any(|scope| {
            matches!(
                scope,
                Scope::Space { .. }
                    | Scope::SpaceMember { .. }
                    | Scope::SpaceRoles { .. }
                    | Scope::SpaceChannels { .. }
                    | Scope::SpaceModeration { .. }
                    | Scope::SpaceChannel { .. }
                    | Scope::SpacePresence { .. }
                    | Scope::SpaceDashboard { .. }
            )
        });
        if scopes.contains(&Scope::SpacesDashboard)
            || scopes.contains(&Scope::AccountProjection)
            || scopes.contains(&Scope::ContactProfiles)
            || (!named && scopes.contains(&Scope::SpaceList))
        {
            self.entries.clear();
            self.bytes = 0;
            return;
        }
        for scope in scopes {
            match *scope {
                Scope::SpaceChannel {
                    room_id,
                    channel_id,
                } => {
                    self.remove((room_id, channel_id));
                }
                // B4: a Space's members, roles, channels and moderation
                // settings change what its channels show as the whole does.
                Scope::Space { room_id }
                | Scope::SpaceMember { room_id, .. }
                | Scope::SpaceRoles { room_id }
                | Scope::SpaceChannels { room_id }
                | Scope::SpaceModeration { room_id } => {
                    for key in self.room_keys(room_id) {
                        self.remove(key);
                    }
                }
                Scope::SpaceMemberProfile { room_id, .. } | Scope::SpacePresence { room_id } => {
                    let voice = self
                        .room_keys(room_id)
                        .into_iter()
                        .filter(|key| {
                            self.entries.get(key).is_some_and(|entry| {
                                entry.state.channel(key.1).is_some_and(|channel| {
                                    channel.channel_type
                                        != hub_core::room_scoped_control::RoomChannelType::TEXT
                                })
                            })
                        })
                        .collect::<Vec<_>>();
                    for key in voice {
                        self.remove(key);
                    }
                }
                // Online presence is aggregated fresh at Space level; read markers are checked by
                // each channel lookup. Neither invalidates unrelated channel summaries.
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contact_profiles_event_clears_the_dashboard_cache() {
        let mut cache = DashboardCache {
            bytes: 7,
            ..DashboardCache::default()
        };
        cache.invalidate(&[Scope::ContactProfiles]);
        assert_eq!(cache.bytes, 0);
        assert!(cache.entries.is_empty());
    }
}

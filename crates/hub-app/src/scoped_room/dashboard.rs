//! T18: local dashboard aggregates over current governance, the content index and ephemeral
//! presence. No network or signed record. P2.1: mentions are counted from the rows the decrypt
//! worker filed once (`super::derived`), never by decrypting unread messages here.
use std::collections::BTreeMap;

use hub_core::ids::{AccountId, RoomId};
use std::sync::{Arc, PoisonError};
mod cache;
pub(super) use cache::DashboardCache;
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedChannelHistory;

use super::{
    ScopedChannelSummary, ScopedProjectionError, ScopedRoomUseCases, carries_messages, governance,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedDashboardParticipant {
    pub account_id: AccountId,
    pub display_name: Option<String>,
    pub blocked: bool,
    pub muted: bool,
    pub deafened: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedDashboardChannel {
    pub summary: ScopedChannelSummary,
    pub mention_count: u32,
    pub mentions_partial: bool,
    pub last_activity_ms: Option<u64>,
    pub participants: Vec<ScopedDashboardParticipant>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceDashboard {
    pub room_id: RoomId,
    pub member_count: u32,
    pub online_count: Option<u32>,
    /// Sum of the existing capped channel badges, a lower bound when a badge reaches100.
    pub unread_count: u32,
    /// Mentions among the current unread creates of each visible channel, at most 100 each.
    pub mention_count: u32,
    pub mentions_partial: bool,
    /// Newest reader-visible, undeleted create, from the activity index.
    pub last_activity_ms: Option<u64>,
    pub channels: Vec<ScopedDashboardChannel>,
}

impl ScopedRoomUseCases {
    pub fn spaces_dashboard(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<Vec<ScopedSpaceDashboard>, ScopedProjectionError> {
        let rooms = self
            .app
            .store()
            .room_scoped_known_rooms()
            .map_err(super::ScopedRoomError::from)?;
        self.spaces_dashboard_for(device, &rooms)
    }

    /// Refreshes only the named Spaces. Missing, departed and archived entries are omitted so
    /// clients can remove those entries while retaining every unrelated cached Space; a Space
    /// that is only settling permissions is served from the last entry read for it, and one that
    /// is unreadable is omitted. One Space that cannot be read does not fail the others.
    pub fn spaces_dashboard_for(
        &self,
        device: &DeviceKeyBundle,
        rooms: &[RoomId],
    ) -> Result<Vec<ScopedSpaceDashboard>, ScopedProjectionError> {
        let local = self.local_account_id()?;
        let directory = self.space_directory().ok();
        let mut dashboard = Vec::new();
        for room in rooms {
            match self.space_dashboard(device, *room, local, directory.as_deref()) {
                Ok(Some(space)) => {
                    self.app
                        .scoped_room_runtime
                        .dashboard
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .serve(*room, space.clone());
                    dashboard.push(space);
                }
                Ok(None) => {
                    self.app
                        .scoped_room_runtime
                        .dashboard
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .forget_served(*room);
                }
                Err(ScopedProjectionError::Room(super::ScopedRoomError::Pending { .. })) => {
                    tracing::debug!(
                        room = ?room,
                        "scoped dashboard: a Space is settling; its last entry is served"
                    );
                    if let Some(space) = self
                        .app
                        .scoped_room_runtime
                        .dashboard
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .served(*room)
                    {
                        dashboard.push(space);
                    }
                }
                Err(error) => tracing::warn!(
                    room = ?room,
                    ?error,
                    "scoped dashboard: a Space could not be read; the rest are returned"
                ),
            }
        }
        Ok(dashboard)
    }

    /// One Space's dashboard entry, `None` when it is not one to list (not a
    /// Space, not a membership, archived or hidden).
    fn space_dashboard(
        &self,
        device: &DeviceKeyBundle,
        room: RoomId,
        local: AccountId,
        directory: Option<&hub_viewbase::SpaceDirectoryReduction>,
    ) -> Result<Option<ScopedSpaceDashboard>, ScopedProjectionError> {
        let state = governance::state(&self.app, room)?;
        if state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::SPACE)
            || !state.is_member(local)
            || state.is_archived()
            || directory.is_some_and(|directory| {
                super::space_directory::space_hidden(directory, &state, local)
            })
        {
            return Ok(None);
        }
        self.settle_permissions(room, super::index::PermissionTarget::All)?;
        super::index::ensure_index_ready(&self.app, room)?;
        let member_count = state.member_count().min(u32::MAX as usize) as u32;
        let online_count = if self.presence_sharing() {
            self.space_online_count(room)?
        } else {
            None
        };
        let mut channels = Vec::new();
        let mut unread_count = 0u32;
        let mut mention_count = 0u32;
        let mut mentions_partial = false;
        let mut last_activity_ms = None;
        for (channel, channel_record) in state.channels() {
            // The hidden expressions channel contributes no list row, unread
            // count, mention or activity.
            if channel_record.expressions {
                continue;
            }
            let Some(history) = state.channel_history(local, channel) else {
                continue;
            };
            let marker = self
                .app
                .store()
                .room_scoped_read_marker(local, room, channel)
                .map_err(super::ScopedRoomError::from)?;
            let (ticket, cached) = self
                .app
                .scoped_room_runtime
                .dashboard
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .lookup(room, channel, &state, marker);
            if let Some(cached) = cached {
                unread_count = unread_count.saturating_add(cached.summary.unread_count);
                mention_count = mention_count.saturating_add(cached.mention_count);
                mentions_partial |= cached.mentions_partial;
                last_activity_ms = last_activity_ms.max(cached.last_activity_ms);
                channels.push(cached);
                continue;
            }
            let Some(summary) = self.project_channel_summary(room, channel, local, &state)? else {
                continue;
            };
            #[cfg(test)]
            {
                self.app
                    .scoped_room_runtime
                    .dashboard
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .channel_builds += 1;
            }
            // Plan slice S1: an app room carries messages like a text channel
            // and a live session like a voice one, so it gets both readings.
            let messages = carries_messages(summary.channel_type);
            let voice =
                summary.channel_type != hub_core::room_scoped_control::RoomChannelType::TEXT;
            // The existing mention query and its counting semantics are unchanged.
            let (channel_mentions, channel_partial) = if messages {
                let (mentions, partial) =
                    self.unread_mentions(room, summary.channel_id, local, history)?;
                (
                    mentions,
                    partial || summary.unread_count >= super::MAX_SCOPED_CHANNEL_UNREAD_COUNT,
                )
            } else {
                (0, false)
            };
            let activity = if messages {
                self.dashboard_activity(device, room, &summary, history)?
            } else {
                None
            };
            let mut participants: BTreeMap<AccountId, ScopedDashboardParticipant> = BTreeMap::new();
            if voice {
                for person in self.voice_participants(room, summary.channel_id)? {
                    if !state.is_member(person.account_id) {
                        continue;
                    }
                    participants
                        .entry(person.account_id)
                        .and_modify(|held| {
                            held.muted &= person.muted;
                            held.deafened &= person.deafened;
                        })
                        .or_insert(ScopedDashboardParticipant {
                            account_id: person.account_id,
                            display_name: person.display_name,
                            blocked: person.blocked,
                            muted: person.muted,
                            deafened: person.deafened,
                        });
                }
            }
            unread_count = unread_count.saturating_add(summary.unread_count);
            mention_count = mention_count.saturating_add(channel_mentions);
            mentions_partial |= channel_partial;
            last_activity_ms = last_activity_ms.max(activity);
            let channel = ScopedDashboardChannel {
                summary,
                mention_count: channel_mentions,
                mentions_partial: channel_partial,
                last_activity_ms: activity,
                participants: participants.into_values().collect(),
            };
            self.app
                .scoped_room_runtime
                .dashboard
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .store(room, channel.summary.channel_id, ticket, channel.clone());
            channels.push(channel);
        }
        channels
            .sort_by_key(|channel| super::projection::channel_sort_key(&state, &channel.summary));

        Ok(Some(ScopedSpaceDashboard {
            room_id: room,
            member_count,
            online_count,
            unread_count,
            mention_count,
            mentions_partial,
            last_activity_ms,
            channels,
        }))
    }

    fn dashboard_activity(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel: &ScopedChannelSummary,
        history: ScopedChannelHistory,
    ) -> Result<Option<u64>, ScopedProjectionError> {
        let _ = device;
        Ok(super::index::latest_activity(
            &self.app,
            room_id,
            channel.channel_id,
            history,
        )?)
    }
}

#[cfg(test)]
mod tests;

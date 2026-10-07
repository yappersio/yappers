//! T18: local dashboard aggregates over current governance, the content index and ephemeral
//! presence. No network or signed record. P2.1: mentions are counted from the rows the decrypt
//! worker filed once (`super::derived`), never by decrypting unread messages here.
use std::collections::BTreeMap;

use hub_core::ids::{AccountId, RoomId};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedChannelHistory;

use super::{
    ScopedChannelSummary, ScopedMessageContent, ScopedProjectionError, ScopedRoomUseCases,
    governance,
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
    /// Newest reader-visible create among each channel's newest100 locally listed creates.
    pub last_activity_ms: Option<u64>,
    pub channels: Vec<ScopedDashboardChannel>,
}

impl ScopedRoomUseCases {
    pub fn spaces_dashboard(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<Vec<ScopedSpaceDashboard>, ScopedProjectionError> {
        let local = self.local_account_id()?;
        let mut dashboard = Vec::new();
        for space in self.list_spaces()? {
            if space.archived {
                continue;
            }
            let state = governance::state(&self.app, space.room_id)?;
            let member_count = state.members().count().min(u32::MAX as usize) as u32;
            let online_count = if self.presence_sharing() {
                Some(
                    self.space_presence(space.room_id)?
                        .iter()
                        .filter(|member| member.online)
                        .count()
                        .min(u32::MAX as usize) as u32,
                )
            } else {
                None
            };
            let mut channels = Vec::new();
            let mut unread_count = 0u32;
            let mut mention_count = 0u32;
            let mut mentions_partial = false;
            let mut last_activity_ms = None;
            for summary in self.channels(space.room_id)? {
                let Some(history) = state.channel_history(local, summary.channel_id) else {
                    continue;
                };
                let text =
                    summary.channel_type == hub_core::room_scoped_control::RoomChannelType::TEXT;
                let (channel_mentions, channel_partial) = if text {
                    let (mentions, partial) =
                        self.unread_mentions(space.room_id, summary.channel_id, local, history)?;
                    (
                        mentions,
                        partial || summary.unread_count >= super::MAX_SCOPED_CHANNEL_UNREAD_COUNT,
                    )
                } else {
                    (0, false)
                };
                let activity = if text {
                    self.dashboard_activity(device, space.room_id, &summary, history)?
                } else {
                    None
                };
                let mut participants: BTreeMap<AccountId, ScopedDashboardParticipant> =
                    BTreeMap::new();
                if !text {
                    for person in self.voice_participants(space.room_id, summary.channel_id)? {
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
                channels.push(ScopedDashboardChannel {
                    summary,
                    mention_count: channel_mentions,
                    mentions_partial: channel_partial,
                    last_activity_ms: activity,
                    participants: participants.into_values().collect(),
                });
            }
            dashboard.push(ScopedSpaceDashboard {
                room_id: space.room_id,
                member_count,
                online_count,
                unread_count,
                mention_count,
                mentions_partial,
                last_activity_ms,
                channels,
            });
        }
        Ok(dashboard)
    }

    fn dashboard_activity(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel: &ScopedChannelSummary,
        history: ScopedChannelHistory,
    ) -> Result<Option<u64>, ScopedProjectionError> {
        let (window, _) = self.timeline_scan(room_id, channel.channel_id, history, None, 100)?;
        for (_, operation_id) in window.into_iter().rev() {
            let view =
                self.scoped_message_view(device, room_id, channel.channel_id, operation_id)?;
            if let Some(view) = view
                && !matches!(view.content, ScopedMessageContent::Deleted)
            {
                return Ok(Some(view.created_at_ms));
            }
        }
        Ok(None)
    }
}

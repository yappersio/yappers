//! T18: local dashboard aggregates over current governance, the existing bounded content
//! index and ephemeral presence. No network, signed record, or new durable index format.
use std::collections::{BTreeMap, HashMap};

use hub_core::ids::{AccountId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedChannelHistory;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use super::{
    ScopedChannelSummary, ScopedMessageContent, ScopedMessageView, ScopedProjectionError,
    ScopedReplyState, ScopedRoomUseCases, governance, member_profiles,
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
    /// Confirmed mentions among at most100 current unread creates per visible channel.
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
            let names =
                member_profiles::member_display_names(&self.app, space.room_id, &state, local);
            let name = names.get(&local).map(String::as_str);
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
                let mut views: HashMap<RoomOperationId, Option<ScopedMessageView>> = HashMap::new();
                let mut channel_mentions = 0u32;
                let mut channel_partial = false;
                if text {
                    let (creates, truncated) = self.dashboard_unread_creates(
                        space.room_id,
                        summary.channel_id,
                        local,
                        history,
                    )?;
                    channel_partial =
                        truncated || summary.unread_count >= super::MAX_SCOPED_CHANNEL_UNREAD_COUNT;
                    for operation_id in creates {
                        let view = self.scoped_message_view(
                            device,
                            space.room_id,
                            summary.channel_id,
                            operation_id,
                        )?;
                        if let Some(view) = &view {
                            channel_partial |= matches!(
                                view.content,
                                ScopedMessageContent::KeyPending
                                    | ScopedMessageContent::ContentPending
                            );
                            if view.author_account_id != local && mentions_reader(view, name) {
                                channel_mentions = channel_mentions.saturating_add(1);
                            }
                        }
                        views.insert(operation_id, view);
                    }
                }
                let activity = if text {
                    self.dashboard_activity(device, space.room_id, &summary, history, &mut views)?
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
        views: &mut HashMap<RoomOperationId, Option<ScopedMessageView>>,
    ) -> Result<Option<u64>, ScopedProjectionError> {
        let (window, _) = self.timeline_scan(room_id, channel.channel_id, history, None, 100)?;
        for (_, operation_id) in window.into_iter().rev() {
            if let std::collections::hash_map::Entry::Vacant(entry) = views.entry(operation_id) {
                entry.insert(self.scoped_message_view(
                    device,
                    room_id,
                    channel.channel_id,
                    operation_id,
                )?);
            }
            if let Some(view) = &views[&operation_id]
                && !matches!(view.content, ScopedMessageContent::Deleted)
            {
                return Ok(Some(view.created_at_ms));
            }
        }
        Ok(None)
    }
}

fn mentions_reader(view: &ScopedMessageView, name: Option<&str>) -> bool {
    let reply = view.reply_to.as_ref().is_some_and(|reply| {
        matches!(
            reply.state,
            ScopedReplyState::Available {
                mentions_reader: true,
                ..
            } | ScopedReplyState::Deleted {
                mentions_reader: true,
                ..
            }
        )
    });
    reply
        || matches!(&view.content, ScopedMessageContent::Available { text: Some(text), .. }
        if name.is_some_and(|name| mentions_name(text, name)))
}

fn fold_mention(value: &str) -> String {
    let letters: String = value
        .nfd()
        .filter(|point| !is_combining_mark(*point))
        .flat_map(|point| if point == '\u{131}' { 'i' } else { point }.to_lowercase())
        .collect();
    letters.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn mentions_name(text: &str, name: &str) -> bool {
    let target = fold_mention(name);
    if target.encode_utf16().count() < 2 {
        return false;
    }
    let haystack = fold_mention(text);
    let needle = format!("@{target}");
    haystack.match_indices(&needle).any(|(at, _)| {
        let word = |point: char| point.is_alphanumeric() || point == '_';
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        !before.is_some_and(|point| word(point) || point == '.') && !after.is_some_and(word)
    })
}

#[cfg(test)]
mod tests {
    use super::mentions_name;
    #[test]
    fn dashboard_mentions_match_existing_bilingual_whole_name_and_address_boundaries() {
        for text in ["Hi @ÇAĞRI", "@cagri'ya", "@Cagri  hello", "(@Cagri)"] {
            assert!(mentions_name(text, "Çağrı"), "{text}");
        }
        for text in [
            "mail@cagri.test",
            "@Cagrilar",
            "prefix.@Cagri",
            "@Cagri_2",
            "@a",
        ] {
            assert!(!mentions_name(text, "Çağrı"), "{text}");
        }
        assert!(mentions_name("hello @Deniz Kaya!", "Deniz   Kaya"));
        assert!(!mentions_name("@a", "a"));
    }
}

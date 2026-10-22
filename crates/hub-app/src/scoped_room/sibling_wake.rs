use super::{
    ScopedRoomUseCases,
    projection::{ScopedMessageContent, ScopedReplyState},
};
use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;

impl ScopedRoomUseCases {
    pub(crate) fn sibling_wake_active_presence(
        &self,
        account: hub_core::ids::AccountId,
        now: u64,
    ) -> std::collections::BTreeSet<hub_core::ids::DeviceId> {
        self.app
            .scoped_room_runtime
            .space_presence()
            .active_devices(account, now)
    }
    pub(crate) fn sibling_wake_message(
        &self,
        device: &DeviceKeyBundle,
        (room, channel, operation): (RoomId, RoomChannelId, RoomOperationId),
    ) -> Option<(u64, bool)> {
        let own = self.local_account_id().ok()?;
        let message = self
            .scoped_message_view(device, room, channel, operation)
            .ok()??;
        if message.author_account_id == own
            || message.blocked_author
            || message.newcomer
            || message.review.is_some()
        {
            return None;
        }
        let ScopedMessageContent::Available { text, .. } = message.content else {
            return None;
        };
        let reply = message.reply_to.is_some_and(|reply| {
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
        let text = text.as_deref().unwrap_or_default();
        let names = self.shared_content_names(room, [own]).ok()?;
        let mut mention = reply
            || names
                .values()
                .any(|name| crate::sibling_wake::mentions_name(text, name));
        if let Ok(account) = self
            .app
            .project_account(own, crate::push_registration::transport::wall_ms())
        {
            mention |= account.profile.is_some_and(|profile| {
                crate::sibling_wake::mentions_name(text, &profile.display_name)
            });
        }
        mention |= message.role_mention;
        Some((message.created_at_ms, mention))
    }
}

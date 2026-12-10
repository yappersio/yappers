//! "My Yapps": the Yapp sessions (instances) this account is part of across its DMs, groups and
//! Space channels, most recently active first, one page at a time.
//!
//! The store keeps an activity index (`webxdc_activity`), so a page reads index rows and one
//! instance row per index row and never the account's whole set. Instances in chats this account
//! is no longer part of (a left or deleted group or Space, a deleted channel, a contact that is no
//! longer accepted) are left out here, where membership is known; a row left out still counts
//! against the call's scan budget, so a long-left Space cannot make one call read everything.

use std::collections::BTreeMap;

use hub_core::ids::{AccountId, RoomChannelId, RoomId};
use hub_store::{WebxdcActivityCursor, WebxdcInstance, WebxdcPlace};

use super::{ScopedRoomError, ScopedRoomUseCases, governance};

/// How many sessions a page holds at most.
pub const MY_YAPPS_PAGE: usize = 30;
/// How many activity rows one call reads at most, kept or refused.
pub const MY_YAPPS_SCAN_BUDGET: usize = 4 * MY_YAPPS_PAGE;

/// Where a session lives, by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MyYappPlace {
    /// A direct conversation with `peer`; the UI names the friend.
    Dm { peer: AccountId },
    /// A group (no `channel_name`) or a Space text channel or app room.
    Channel {
        room_id: RoomId,
        channel_id: RoomChannelId,
        /// The group's or the Space's name.
        space_name: String,
        /// The channel's name inside a Space; `None` in a group, whose one channel is its chat.
        channel_name: Option<String>,
        /// A Space app room: the room itself is the Yapp.
        app_room: bool,
    },
}

/// One session of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MyYappSession {
    pub record: WebxdcInstance,
    pub place: MyYappPlace,
    pub last_activity_ms: u64,
    /// This exact device hosts the Yapp (ADR 0069 `isHost`: it sent it and holds the mark).
    pub is_host: bool,
    /// An update is stored that no open view of this device has received yet.
    pub has_unseen: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MyYappsPage {
    pub sessions: Vec<MyYappSession>,
    /// The cursor of the next page, `None` at the end.
    pub next: Option<WebxdcActivityCursor>,
    /// How many activity rows the call read.
    pub scanned: usize,
}

/// What one room resolves to for a session: its names, or `None` when the account is not part of
/// it (any more).
type RoomNames = Option<(String, bool)>;

impl ScopedRoomUseCases {
    /// A page of this account's Yapp sessions after `after`. `extra_keep` lets the caller drop
    /// rows of its own (a locked chat) before they cost a name lookup.
    pub fn my_yapp_sessions(
        &self,
        after: Option<&WebxdcActivityCursor>,
        limit: usize,
        extra_keep: &mut dyn FnMut(&WebxdcInstance) -> bool,
    ) -> Result<MyYappsPage, ScopedRoomError> {
        let account = self.local_account_id()?;
        let leaving = self.pending_leaves();
        let webxdc = self.app.store().webxdc_state();
        let views = self.app.store().account_views();
        let mut rooms: BTreeMap<RoomId, RoomNames> = BTreeMap::new();
        let mut places: BTreeMap<hub_core::webxdc::WebxdcInstanceId, MyYappPlace> = BTreeMap::new();
        let mut keep = |record: &WebxdcInstance| -> bool {
            if !extra_keep(record) {
                return false;
            }
            let place = match record.place {
                WebxdcPlace::Dm { peer, .. } => {
                    // A contact this account no longer has is a chat that is gone; an answer not
                    // known yet keeps the row.
                    if matches!(
                        views.accepted_contact_status(account, peer),
                        Ok(Some(false))
                    ) {
                        return false;
                    }
                    MyYappPlace::Dm { peer }
                }
                WebxdcPlace::Channel {
                    room_id,
                    channel_id,
                    ..
                }
                | WebxdcPlace::AppRoom {
                    room_id,
                    channel_id,
                    ..
                } => {
                    if leaving.contains(&room_id) {
                        return false;
                    }
                    let held = rooms
                        .entry(room_id)
                        .or_insert_with(|| self.room_names(room_id, account));
                    let Some((space_name, is_space)) = held.clone() else {
                        return false;
                    };
                    let Some(channel_name) = self.channel_name(room_id, channel_id) else {
                        return false;
                    };
                    MyYappPlace::Channel {
                        room_id,
                        channel_id,
                        space_name,
                        channel_name: is_space.then_some(channel_name),
                        app_room: matches!(record.place, WebxdcPlace::AppRoom { .. }),
                    }
                }
            };
            places.insert(record.instance, place);
            true
        };
        let page =
            webxdc.recent_instances(account, after, limit, MY_YAPPS_SCAN_BUDGET, &mut keep)?;
        let mut sessions = Vec::with_capacity(page.rows.len());
        for row in page.rows {
            let Some(place) = places.remove(&row.record.instance) else {
                continue;
            };
            let record = row.record;
            let is_host = record.created_by == account
                && webxdc.is_hosted(account, &record.instance).unwrap_or(false);
            let has_unseen = record.next_serial.saturating_sub(1) > record.last_seen_serial;
            sessions.push(MyYappSession {
                record,
                place,
                last_activity_ms: row.last_activity_ms,
                is_host,
                has_unseen,
            });
        }
        Ok(MyYappsPage {
            sessions,
            next: page.next,
            scanned: page.scanned,
        })
    }

    /// Where a channel or app room Yapp lives, by name: the group's or Space's name and, in a
    /// Space, the channel's. `None` once `account` is no longer a member or the channel is gone.
    pub(crate) fn yapp_place_names(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        account: AccountId,
    ) -> Option<(String, Option<String>)> {
        let (space_name, is_space) = self.room_names(room_id, account)?;
        let channel_name = self.channel_name(room_id, channel_id)?;
        Some((space_name, is_space.then_some(channel_name)))
    }

    /// The room's name and whether it is a Space (not a group), when `account` is a current
    /// member of a room that still exists.
    fn room_names(&self, room_id: RoomId, account: AccountId) -> RoomNames {
        let state = governance::state(&self.app, room_id).ok()?;
        let name = state.name()?;
        if !state.is_member(account) || state.is_archived() {
            return None;
        }
        let is_space = state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::SPACE);
        Some((name.as_str().to_owned(), is_space))
    }

    /// The channel's name while it exists and is not archived.
    fn channel_name(&self, room_id: RoomId, channel_id: RoomChannelId) -> Option<String> {
        let state = governance::state(&self.app, room_id).ok()?;
        let channel = state
            .channel(channel_id)
            .filter(|channel| channel.archived.is_none())?;
        Some(channel.name.as_str().to_owned())
    }
}

//! Large Spaces on the desktop (P-PRESENCE-SCALE; see `hub_app`'s `viewing`,
//! `member_profiles` and `mention_notice` modules).
//!
//! - `scoped_set_on_screen` tells the app which Space the window shows and
//!   which channel of it is open, or none: the Space on screen keeps five
//!   outbound sessions and every other joined Space two, the Space's
//!   sessions learn the open channel, and typing reaches only the viewers of
//!   a channel. The view calls it on every change, and with no Space when
//!   the window hides.
//! - `scoped_space_members_page` lists a Space's members one page at a time,
//!   for a virtualized member list, and `scoped_request_member_cards` asks
//!   the Space's sessions for the newer cards of the rows on screen; the
//!   `spaceMemberProfiles` invalidation names the members whose card was
//!   stored, and `scoped_space_members_by_id` reads those rows alone.
//! - `scoped_shared_spaces` says which of the reader's Spaces list each of a
//!   batch of accounts from the governance already in memory, without the
//!   operations lock.
//! - `scoped_member_photo` reads the photo a member shows in a Space,
//!   fetching it from the Space's sessions first when this device does not
//!   hold it.
//! - `scoped_send_message`'s `mentions` names the accounts the mention picker
//!   picked: each is told of the message (`scoped_spaces.rs`).

use std::sync::{Arc, atomic::Ordering};

use hub_app::{ScopedMemberPhoto, ScopedSpaceAvatarFetchError};
use hub_core::ids::{AccountId, RoomId};
use serde::Serialize;

use crate::network::DesktopScopedSpaceAvatarFetchNetworkError;

use super::scoped_space_settings::map_scoped_space_avatar_fetch_network_error;
use super::scoped_spaces::{
    ScopedErrorKind, ScopedSpaceMemberDto, map_scoped_projection_error, map_scoped_room_error,
    parse_scoped_account_id, parse_scoped_channel_id, parse_scoped_room_id, scoped_invalid_input,
    scoped_space_member_dto,
};
use super::{DesktopState, DesktopStateError, encode_id};

/// The most members one `scoped_space_members_page` returns.
const MAX_MEMBER_PAGE: usize = 500;

/// One page of a Space's members: `next` is the cursor of the page after
/// it, `null` on the last; `total` counts the Space's members.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceMembersPageResponse {
    members: Vec<ScopedSpaceMemberDto>,
    next: Option<String>,
    total: usize,
    /// How many members declare themselves automated (bots): the member list says so.
    bots: usize,
}

/// G7-01: the member rows `scoped_space_members_by_id` read, current members only.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceMembersByIdResponse {
    members: Vec<ScopedSpaceMemberDto>,
}

/// One account's Spaces of the reader's that list it, from `scoped_shared_spaces`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSharedSpacesDto {
    account_id: String,
    space_ids: Vec<String>,
}

/// `scoped_shared_spaces`' answer: one entry per asked account, in the order asked.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSharedSpacesResponse {
    accounts: Vec<ScopedSharedSpacesDto>,
}

/// #52: one page of a picker's member search: `next` is the opaque cursor
/// of the page after it, `null` on the last.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceMemberSearchResponse {
    members: Vec<ScopedSpaceMemberDto>,
    next: Option<String>,
}

impl DesktopState {
    /// What the window shows: the Space `space_id` with `channel_id` open,
    /// or nothing for no `space_id` (see the module doc).
    pub fn scoped_set_on_screen(
        &self,
        space_id: Option<String>,
        channel_id: Option<String>,
    ) -> Result<(), DesktopStateError> {
        let room_id = space_id.as_deref().map(parse_scoped_room_id).transpose()?;
        let channel_id = channel_id
            .as_deref()
            .map(parse_scoped_channel_id)
            .transpose()?;
        if room_id.is_none() && channel_id.is_some() {
            return Err(scoped_invalid_input());
        }
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .set_on_screen(room_id, channel_id)
            .map_err(map_scoped_room_error)
    }

    /// Asks the Space's sessions for the newer cards of `account_ids`, the
    /// member rows on screen (see the module doc). Never waits for them.
    pub fn scoped_request_member_cards(
        &self,
        space_id: String,
        account_ids: Vec<String>,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let accounts = account_ids
            .iter()
            .map(|account_id| parse_scoped_account_id(account_id))
            .collect::<Result<Vec<AccountId>, _>>()?;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .request_member_cards(room_id, &accounts)
            .map_err(map_scoped_room_error)
    }

    /// Which of the reader's Spaces list each of `account_ids`, at most [`MAX_MEMBER_PAGE`] of
    /// them, for what the window shows of an account the reader decides about (owner,
    /// 2026-10-24). It reads only governance already in memory (`shared_spaces` loads no room
    /// and waits on no writer), never takes the operations lock, and runs off the async workers
    /// (`run_store_work`): a send is never held up by it, and it by no send.
    pub fn scoped_shared_spaces(
        &self,
        account_ids: Vec<String>,
    ) -> Result<ScopedSharedSpacesResponse, DesktopStateError> {
        if account_ids.len() > MAX_MEMBER_PAGE {
            return Err(scoped_invalid_input());
        }
        let accounts = account_ids
            .iter()
            .map(|account_id| parse_scoped_account_id(account_id))
            .collect::<Result<Vec<AccountId>, _>>()?;
        self.ready_account()?;
        let shared = hub_app::run_store_work(|| self.app.scoped_rooms().shared_spaces(&accounts))
            .map_err(map_scoped_projection_error)?;
        Ok(ScopedSharedSpacesResponse {
            accounts: shared
                .into_iter()
                .map(|(account_id, room_ids)| ScopedSharedSpacesDto {
                    account_id: encode_id(account_id.as_bytes()),
                    space_ids: room_ids
                        .into_iter()
                        .map(|room_id| encode_id(room_id.as_bytes()))
                        .collect(),
                })
                .collect(),
        })
    }

    /// At most `limit` members of `space_id` after the cursor `after`, in
    /// ascending account order (see the module doc); `limit` is capped at
    /// [`MAX_MEMBER_PAGE`].
    pub async fn scoped_space_members_page(
        &self,
        space_id: String,
        after: Option<String>,
        limit: usize,
    ) -> Result<ScopedSpaceMembersPageResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let after = after.as_deref().map(parse_scoped_account_id).transpose()?;
        let page = self
            .read_ready(|| {
                self.app
                    .scoped_rooms()
                    .space_members_page(room_id, after, limit.min(MAX_MEMBER_PAGE))
                    .map_err(map_scoped_projection_error)
            })
            .await?;
        Ok(ScopedSpaceMembersPageResponse {
            members: page
                .members
                .into_iter()
                .map(scoped_space_member_dto)
                .collect(),
            next: page.next.map(|account_id| encode_id(account_id.as_bytes())),
            total: page.total,
            bots: page.bots,
        })
    }

    /// G7-01: the member rows of `account_ids` in `space_id`, at most [`MAX_MEMBER_PAGE`] of
    /// them, for the rows a `spaceMemberProfiles` invalidation names; a non-member is left out.
    pub async fn scoped_space_members_by_id(
        &self,
        space_id: String,
        account_ids: Vec<String>,
    ) -> Result<ScopedSpaceMembersByIdResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        if account_ids.len() > MAX_MEMBER_PAGE {
            return Err(scoped_invalid_input());
        }
        let accounts = account_ids
            .iter()
            .map(|account_id| parse_scoped_account_id(account_id))
            .collect::<Result<Vec<AccountId>, _>>()?;
        let members = self
            .read_ready(|| {
                self.app
                    .scoped_rooms()
                    .space_members_by_id(room_id, &accounts)
                    .map_err(map_scoped_projection_error)
            })
            .await?;
        Ok(ScopedSpaceMembersByIdResponse {
            members: members.into_iter().map(scoped_space_member_dto).collect(),
        })
    }

    /// #52: the members of `space_id` a picker's `query` names, a page at a
    /// time (`ScopedRoomUseCases::search_space_members`).
    pub async fn scoped_search_space_members(
        &self,
        space_id: String,
        query: String,
        after: Option<String>,
        limit: usize,
    ) -> Result<ScopedSpaceMemberSearchResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let after = after
            .map(|cursor| {
                data_encoding::HEXLOWER
                    .decode(cursor.as_bytes())
                    .map_err(|_| scoped_invalid_input())
            })
            .transpose()?;
        let page = self
            .read_ready(|| {
                self.app
                    .scoped_rooms()
                    .search_space_members(room_id, &query, after.as_deref(), limit)
                    .map_err(map_scoped_projection_error)
            })
            .await?;
        Ok(ScopedSpaceMemberSearchResponse {
            members: page
                .members
                .into_iter()
                .map(scoped_space_member_dto)
                .collect(),
            next: page.next.map(|cursor| encode_id(&cursor)),
        })
    }

    /// The photo the member `account_id` shows in `space_id`, as raw bytes:
    /// empty when it shows none. A photo this device does not hold yet is
    /// fetched first, as the Space avatar is (`scoped_fetch_space_avatar`),
    /// never holding the network or operations lock across the download.
    pub async fn scoped_member_photo(
        &self,
        space_id: String,
        account_id: String,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        match self.read_member_photo(room_id, account_id).await? {
            ScopedMemberPhoto::Photo(avatar) => return Ok(avatar.into_inner()),
            ScopedMemberPhoto::None => return Ok(Vec::new()),
            ScopedMemberPhoto::NotDownloaded => {}
        }
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let _slot = self.attachment_fetch_slot().await?;
        let mut network = self.network.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        }
        network
            .ensure_running(Arc::clone(&self.app))
            .await
            .map_err(|error| map_scoped_space_avatar_fetch_network_error(error.into()))?;
        let fetcher = network
            .attachment_fetcher(DesktopScopedSpaceAvatarFetchNetworkError::Unconfigured)
            .map_err(map_scoped_space_avatar_fetch_network_error)?;
        drop(network);
        let fetched = self
            .until_shutdown(fetcher.fetch_scoped_member_photo(room_id, account_id))
            .await;
        match fetched {
            None => {
                return Err(DesktopStateError::Scoped(
                    ScopedErrorKind::NetworkUnavailable,
                ));
            }
            Some(Ok(()) | Err(ScopedSpaceAvatarFetchError::AlreadyAvailable)) => {}
            Some(Err(ScopedSpaceAvatarFetchError::NoMemberPhoto { .. })) => return Ok(Vec::new()),
            Some(Err(other)) => {
                return Err(map_scoped_space_avatar_fetch_network_error(other.into()));
            }
        }
        match self.read_member_photo(room_id, account_id).await? {
            ScopedMemberPhoto::Photo(avatar) => Ok(avatar.into_inner()),
            ScopedMemberPhoto::None | ScopedMemberPhoto::NotDownloaded => Ok(Vec::new()),
        }
    }

    /// What this device holds of the photo `account_id` shows in `room_id`.
    async fn read_member_photo(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<ScopedMemberPhoto, DesktopStateError> {
        // `content_blobs` before `operations`, as in `scoped_space_avatar_image`.
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .member_photo(&blobs, room_id, account_id)
            .await
            .map_err(map_scoped_room_error)
    }
}

//! The Space join preview on the desktop (test round 1, T8; see `hub_app`'s
//! `join_preview` and `account_join_preview`): what an invite link, a join
//! link or a Space code joins, before any request is sent, for the join
//! dialog and the card a link in a message shows.
//!
//! Every verdict is a typed answer, not an error: `open`, `alreadyMember`,
//! `expired`, `revoked`, `notForYou`, `invalid`, `unreachable`,
//! `needsUpdate` and `needsClick` (M-06: a preview nobody asked for dialed
//! nothing, since the link names a private address or a relay the user did
//! not choose; asking again with the user's click dials it). The
//! network is started when it is not running; one that cannot start still
//! previews from this device's own state, so a joined, expired, foreign or
//! malformed link shows as such offline. Like `scoped_redeem_invite_link`,
//! nothing here holds `self.operations` across a network call, and the
//! network itself is let go before the preview waits on a peer.

use std::sync::Arc;

use hub_app::{
    ScopedJoinLinkKind, ScopedJoinPreview, ScopedJoinPreviewDetails, ScopedJoinPreviewStatus,
    ScopedPreviewDial,
};
use hub_core::{
    room_permissions::RoomHistoryEntitlement, room_scoped_control::RoomScopedJoinPolicy,
};
use serde::Serialize;

use super::{DesktopState, DesktopStateError, NetworkOperationContext, encode_id, now_ms};

/// The longest input a preview reads: past it, no link or code fits.
const MAX_PREVIEW_INPUT_BYTES: usize = 16 * 1_024;

/// One preview (see the module doc).
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedJoinPreviewResponse {
    /// `open`, `alreadyMember`, `expired`, `revoked`, `notForYou`,
    /// `invalid`, `unreachable`, `needsUpdate` or `needsClick`.
    status: &'static str,
    /// The Space the link joins; null for input that stands for no link.
    space_id: Option<String>,
    /// `invite` or `join`; null exactly when `spaceId` is.
    link_kind: Option<&'static str>,
    /// The link's text: the input itself, or what the code stands for.
    link_text: Option<String>,
    /// The Space name the link's device signed into it, shown while the
    /// details are not known.
    hinted_name: Option<String>,
    /// Present for `open`, and for `alreadyMember` when this device holds
    /// the Space.
    details: Option<ScopedJoinPreviewDetailsDto>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedJoinPreviewDetailsDto {
    space_name: String,
    member_count: u32,
    /// Null when the answering device does not read presence.
    online_count: Option<u32>,
    /// The invite's issuer, or for a join link the answering device's
    /// account, when its name is known.
    inviter_name: Option<String>,
    /// `invite` (an invite link, which joins at once), or the Space's join
    /// policy for a join link: `approval`, `open` or `invite_only`.
    admission: &'static str,
    /// When the invite expires; null for a join link.
    expires_at_ms: Option<u64>,
    /// `all` (the joiner chooses a window) or `fromGrant` (only what follows
    /// the join, which hides the history line); null when the answering
    /// device did not say.
    history_policy: Option<&'static str>,
}

impl DesktopState {
    /// Previews `link_or_code` (see the module doc); `dial` says whether the
    /// user asked (M-06).
    pub async fn scoped_preview_join(
        &self,
        link_or_code: String,
        dial: ScopedPreviewDial,
    ) -> Result<ScopedJoinPreviewResponse, DesktopStateError> {
        self.checked_join_preview(&link_or_code, dial)
            .await
            .map(scoped_join_preview_response)
    }

    pub(crate) async fn checked_join_preview(
        &self,
        link_or_code: &str,
        dial: ScopedPreviewDial,
    ) -> Result<ScopedJoinPreview, DesktopStateError> {
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        self.ensure_join_preview_current(context)?;
        let preview = self.read_join_preview(context, link_or_code, dial).await?;
        self.publish_join_preview(context, preview).await
    }

    fn ensure_join_preview_current(
        &self,
        context: NetworkOperationContext,
    ) -> Result<(), DesktopStateError> {
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        // Runtime identity alone may lag a revoke received from a sibling.
        let devices = self
            .app
            .devices()
            .list()
            .map_err(|_| DesktopStateError::DeviceProjection)?;
        if devices.account_id != context.identity.account_id()
            || !devices.devices.iter().any(|device| {
                device.is_local
                    && device.status == hub_app::DeviceAuthorityStatus::Active
                    && device.device_id == context.identity.device_id()
                    && device.device_generation == context.identity.device_generation()
                    && device.iroh_endpoint_id == Some(context.identity.iroh_endpoint_id())
            })
        {
            return Err(DesktopStateError::DeviceProjection);
        }
        Ok(())
    }

    async fn read_join_preview(
        &self,
        context: NetworkOperationContext,
        link_or_code: &str,
        dial: ScopedPreviewDial,
    ) -> Result<ScopedJoinPreview, DesktopStateError> {
        let now = now_ms();
        if link_or_code.len() > MAX_PREVIEW_INPUT_BYTES {
            return Ok(ScopedJoinPreview {
                link: None,
                status: ScopedJoinPreviewStatus::Invalid,
            });
        }
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let previewer = {
            let mut network = self.network.lock().await;
            self.ensure_join_preview_current(context)?;
            network
                .scoped_join_previewer(Arc::clone(&self.app), link_or_code)
                .await
        };
        self.ensure_join_preview_current(context)?;
        let preview = match previewer {
            Ok(previewer) => previewer.preview(link_or_code, now, dial).await,
            Err(error) => {
                tracing::debug!(?error, "join preview: the network is unavailable");
                let use_cases = self.app.scoped_rooms();
                use_cases.preview_join_offline(link_or_code, now).await
            }
        };
        Ok(preview)
    }

    async fn publish_join_preview(
        &self,
        context: NetworkOperationContext,
        preview: ScopedJoinPreview,
    ) -> Result<ScopedJoinPreview, DesktopStateError> {
        let _operation = self.operations.write().await;
        self.ensure_join_preview_current(context)?;
        Ok(preview)
    }
}

fn scoped_join_preview_response(preview: ScopedJoinPreview) -> ScopedJoinPreviewResponse {
    let kind = preview.link.as_ref().map(|link| link.kind);
    let (status, details) = match preview.status {
        ScopedJoinPreviewStatus::Open(details) => ("open", Some(details)),
        ScopedJoinPreviewStatus::AlreadyMember(details) => ("alreadyMember", details),
        ScopedJoinPreviewStatus::Expired => ("expired", None),
        ScopedJoinPreviewStatus::Revoked => ("revoked", None),
        ScopedJoinPreviewStatus::NotForYou => ("notForYou", None),
        ScopedJoinPreviewStatus::Invalid => ("invalid", None),
        ScopedJoinPreviewStatus::Unreachable => ("unreachable", None),
        ScopedJoinPreviewStatus::NeedsUpdate => ("needsUpdate", None),
        ScopedJoinPreviewStatus::NeedsClick => ("needsClick", None),
    };
    let link = preview.link;
    ScopedJoinPreviewResponse {
        status,
        space_id: link.as_ref().map(|link| encode_id(link.room_id.as_bytes())),
        link_kind: kind.map(|kind| match kind {
            ScopedJoinLinkKind::Invite => "invite",
            ScopedJoinLinkKind::Join => "join",
        }),
        hinted_name: link.as_ref().and_then(|link| link.hinted_name.clone()),
        link_text: link.map(|link| link.link_text),
        details: details.map(|details| details_dto(details, kind)),
    }
}

fn details_dto(
    details: ScopedJoinPreviewDetails,
    kind: Option<ScopedJoinLinkKind>,
) -> ScopedJoinPreviewDetailsDto {
    let admission = match kind {
        Some(ScopedJoinLinkKind::Invite) => "invite",
        _ if details.join_policy == RoomScopedJoinPolicy::APPROVAL => "approval",
        _ if details.join_policy == RoomScopedJoinPolicy::OPEN => "open",
        _ => "invite_only",
    };
    let history_policy = details.history_policy.map(|history| {
        if history == RoomHistoryEntitlement::FROM_GRANT {
            "fromGrant"
        } else {
            "all"
        }
    });
    ScopedJoinPreviewDetailsDto {
        space_name: details.space_name,
        member_count: details.member_count,
        online_count: details.online_count,
        inviter_name: details.inviter_name,
        admission,
        expires_at_ms: details.invite_expires_at_ms,
        history_policy,
    }
}

#[cfg(test)]
mod tests {
    use hub_app::ScopedJoinPreviewLink;
    use hub_core::ids::RoomId;

    use super::*;

    fn link(kind: ScopedJoinLinkKind) -> ScopedJoinPreviewLink {
        ScopedJoinPreviewLink {
            room_id: RoomId::from_bytes([0xAB; 32]),
            kind,
            hinted_name: Some("Book club".to_owned()),
            link_text: "yapjoin1:AAAA".to_owned(),
        }
    }

    fn details(join_policy: RoomScopedJoinPolicy) -> ScopedJoinPreviewDetails {
        ScopedJoinPreviewDetails {
            space_name: "Book club".to_owned(),
            member_count: 12,
            online_count: Some(3),
            inviter_name: Some("Ada".to_owned()),
            join_policy,
            invite_expires_at_ms: None,
            history_policy: Some(RoomHistoryEntitlement::ALL_RETAINED),
        }
    }

    /// The bridge's contract (`scopedJoinPreviewBridge.ts`): camelCase
    /// fields, the status strings, and the admission of each link kind.
    #[test]
    fn previews_serialize_as_the_bridge_reads_them() {
        let open = scoped_join_preview_response(ScopedJoinPreview {
            link: Some(link(ScopedJoinLinkKind::Join)),
            status: ScopedJoinPreviewStatus::Open(details(RoomScopedJoinPolicy::APPROVAL)),
        });
        assert_eq!(
            serde_json::to_value(&open).expect("serialize"),
            serde_json::json!({
                "status": "open",
                "spaceId": "ab".repeat(32),
                "linkKind": "join",
                "linkText": "yapjoin1:AAAA",
                "hintedName": "Book club",
                "details": {
                    "spaceName": "Book club",
                    "memberCount": 12,
                    "onlineCount": 3,
                    "inviterName": "Ada",
                    "admission": "approval",
                    "expiresAtMs": null,
                    "historyPolicy": "all",
                },
            })
        );

        let from_grant = ScopedJoinPreviewDetails {
            history_policy: Some(RoomHistoryEntitlement::FROM_GRANT),
            ..details(RoomScopedJoinPolicy::OPEN)
        };
        let from_grant = scoped_join_preview_response(ScopedJoinPreview {
            link: Some(link(ScopedJoinLinkKind::Join)),
            status: ScopedJoinPreviewStatus::Open(from_grant),
        });
        let policy = from_grant
            .details
            .as_ref()
            .and_then(|details| details.history_policy);
        assert_eq!(policy, Some("fromGrant"));

        let unstated = ScopedJoinPreviewDetails {
            history_policy: None,
            ..details(RoomScopedJoinPolicy::OPEN)
        };
        let unstated = scoped_join_preview_response(ScopedJoinPreview {
            link: Some(link(ScopedJoinLinkKind::Join)),
            status: ScopedJoinPreviewStatus::Open(unstated),
        });
        assert_eq!(
            unstated
                .details
                .as_ref()
                .and_then(|details| details.history_policy),
            None
        );

        let invite_only = details(RoomScopedJoinPolicy::INVITE_ONLY);
        let member = scoped_join_preview_response(ScopedJoinPreview {
            link: Some(link(ScopedJoinLinkKind::Invite)),
            status: ScopedJoinPreviewStatus::AlreadyMember(Some(invite_only)),
        });
        assert_eq!(member.status, "alreadyMember");
        assert_eq!(member.link_kind, Some("invite"));
        let admission = member.details.as_ref().map(|details| details.admission);
        assert_eq!(admission, Some("invite"));

        for (status, expected) in [
            (ScopedJoinPreviewStatus::Expired, "expired"),
            (ScopedJoinPreviewStatus::Revoked, "revoked"),
            (ScopedJoinPreviewStatus::NotForYou, "notForYou"),
            (ScopedJoinPreviewStatus::Unreachable, "unreachable"),
            (ScopedJoinPreviewStatus::NeedsUpdate, "needsUpdate"),
            (ScopedJoinPreviewStatus::NeedsClick, "needsClick"),
            (
                ScopedJoinPreviewStatus::AlreadyMember(None),
                "alreadyMember",
            ),
        ] {
            let response = scoped_join_preview_response(ScopedJoinPreview {
                link: Some(link(ScopedJoinLinkKind::Join)),
                status,
            });
            assert_eq!(response.status, expected);
            assert_eq!(response.details, None);
            assert_eq!(response.hinted_name.as_deref(), Some("Book club"));
        }

        let invalid = scoped_join_preview_response(ScopedJoinPreview {
            link: None,
            status: ScopedJoinPreviewStatus::Invalid,
        });
        assert_eq!(
            serde_json::to_value(&invalid).expect("serialize"),
            serde_json::json!({
                "status": "invalid",
                "spaceId": null,
                "linkKind": null,
                "linkText": null,
                "hintedName": null,
                "details": null,
            })
        );
    }
}

#[cfg(all(test, windows))]
#[path = "join_preview_lifetime_tests.rs"]
mod lifetime_tests;

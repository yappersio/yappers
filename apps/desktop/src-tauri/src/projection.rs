use hub_app::{
    AccountContactState, AccountDeviceList, AccountProjection, DeviceAuthorityStatus, HubApp,
};
use hub_store::LocalIdentity;
use serde::Serialize;

use crate::state::{
    DesktopStateError, DeviceBook, DeviceDetails, DeviceRemoval, account_restore_reason_code,
    encode_id,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyAccountSnapshot {
    pub account_id: String,
    pub device_id: String,
    pub device_generation: u32,
    pub profile: Option<ProfileSnapshot>,
    pub friend_invite: Option<String>,
    pub contacts: Vec<ContactSnapshot>,
    pub devices: DeviceListSnapshot,
    pub is_admin: bool,
    pub backup_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mailbox_recovery: Option<MailboxRecoverySnapshot>,
    /// #182: when this device was restored from the words, for the history hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restored_at_ms: Option<u64>,
    /// T49: the words the approving device is comparing, or null.
    pub pairing_approval: Option<ApproverComparisonSnapshot>,
    /// #79: the `hubjoin:` code this device shows, or null.
    pub pairing_invitation: Option<crate::state::PairingInvitationSnapshot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproverComparisonSnapshot {
    pub session_id: String,
    /// The four words to read, for a scanned code; `None` while the person picks instead.
    pub words: Option<[String; 4]>,
    /// D2/HUNT-pairing-1: for a code this device showed, the four words and three same-list
    /// decoys in a host-shuffled order. The host alone knows which four are right.
    pub candidates: Option<[String; 7]>,
    pub account_id: String,
    pub display_name: Option<String>,
    pub expires_at_ms: u64,
    pub confirmed: bool,
}

impl ReadyAccountSnapshot {
    /// The hex ids of accepted contacts, for the chat-lock list's stale-row read.
    pub(crate) fn accepted_contact_ids(&self) -> impl Iterator<Item = &str> {
        self.contacts
            .iter()
            .filter(|contact| matches!(contact.state, ContactSnapshotState::Accepted))
            .map(|contact| contact.account_id.as_str())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxRecoverySnapshot {
    pub retrying: bool,
    /// Why the mailbox part is incomplete, as the restore-status DTO names it.
    pub reason: Option<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSnapshot {
    pub(crate) display_name: String,
    about: Option<String>,
    status: Option<String>,
    has_avatar: bool,
    /// R4-C-02: the photo's hash (hex), what a view keys its photo read by.
    photo_hash: Option<String>,
    banner: Option<String>,
    /// The account declares itself automated (a bot); the snapshot reads it like a contact's.
    automated: bool,
    /// An AI model operates the bot (docs/design/bot-mcp.md 5.8).
    ai_operated: bool,
    revision: u64,
    accepts_pokes: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactSnapshot {
    account_id: String,
    state: ContactSnapshotState,
    request_id: Option<String>,
    profile: Option<ContactProfileSnapshot>,
    can_accept: bool,
    can_ignore: bool,
    can_block: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactProfileSnapshot {
    display_name: String,
    about: Option<String>,
    status: Option<String>,
    has_avatar: bool,
    /// R4-C-02: the card photo's hash (hex); `null` for a request's preview.
    photo_hash: Option<String>,
    banner: Option<String>,
    /// The contact's card declares the account automated (a bot): a BOT badge by its name.
    automated: bool,
    /// The contact's card declares the bot AI-operated: an AI badge by the BOT badge.
    ai_operated: bool,
    revision: Option<u64>,
    accepts_pokes: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ContactSnapshotState {
    Restoring,
    Pending,
    Ignored,
    Accepted,
    Blocked,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceListSnapshot {
    manifest_id: String,
    items: Vec<DeviceSnapshot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceSnapshot {
    device_id: String,
    device_generation: u32,
    status: DeviceStatusSnapshot,
    is_local: bool,
    iroh_endpoint_id: Option<String>,
    /// The machine's host name; this device's own, else unknown (see `state/device_book.rs`
    /// for where each of these four comes from).
    name: Option<String>,
    /// The operating system, as `std::env::consts::OS` names it; this device's own.
    platform: Option<String>,
    /// When this machine saw the device join the account.
    added_at_ms: Option<u64>,
    /// The last time the device was seen active: now, for this device.
    last_active_at_ms: Option<u64>,
    /// #34: not seen for 14 days; the Home strip names it.
    unused: bool,
    /// #84: on a restored device, not seen since this restore; only the restore step's review uses it.
    unseen_since_restore: bool,
    /// #34: not seen for 30 days: no longer dialed until it is seen again.
    inactive: bool,
    /// #180: a removal this machine runs in the background: removing (friends re-sync before it
    /// is signed), publishing (signed here, going out) or failed; `null` otherwise.
    removal: Option<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum DeviceStatusSnapshot {
    Active,
    Pending,
    Revoked,
    Conflict,
    Inactive,
}

pub fn ready_account_snapshot(
    app: &HubApp,
    identity: LocalIdentity,
    now_ms: u64,
    friend_invite: Option<String>,
    device_book: &DeviceBook,
    pairing_approval: Option<ApproverComparisonSnapshot>,
    pairing_invitation: Option<crate::state::PairingInvitationSnapshot>,
) -> Result<ReadyAccountSnapshot, DesktopStateError> {
    let projection = app
        .project_ready_account(identity.account_id(), now_ms)
        .map_err(|error| DesktopStateError::AccountProjection(Box::new(error)))?;
    let devices = projection.devices;
    let projection = projection.account;
    // A ready account with no record of this device is one created, imported or paired just now.
    device_book.note_added(
        &encode_id(identity.device_id().as_bytes()),
        identity.device_generation(),
        now_ms,
    );
    let details: Vec<DeviceDetails> = devices
        .devices
        .iter()
        .map(|device| {
            let device_id = encode_id(device.device_id.as_bytes());
            let mut details = device_book.details(
                &device_id,
                device.device_generation,
                device.is_local,
                now_ms,
            );
            if device.is_local {
                if let Some(name) = app.local_device_label_name() {
                    details.name = Some(name);
                }
            } else if let Some(seen) = app.own_device_seen(
                (device.device_id, device.device_generation),
                device.status,
                now_ms,
            ) {
                details.name = seen.name;
                details.platform = seen.platform;
                details.last_active_at_ms = seen.last_seen_ms;
                let kept = device_book.kept(&device_id, device.device_generation, now_ms);
                details.unused = seen.unused && !kept;
                details.unseen_since_restore = seen.unseen_since_restore && !kept;
                details.inactive = seen.inactive;
            }
            // A removal that failed, or was interrupted before it signed, is cleared once the
            // account's records show the device revoked: the removal did happen.
            if device.status == DeviceAuthorityStatus::Revoked
                && details.removal == Some(DeviceRemoval::Failed)
            {
                details.removal = None;
            }
            details
        })
        .collect();
    let is_admin = app
        .has_local_root(identity.account_id())
        .map_err(|_| DesktopStateError::DeviceProjection)?;
    let backup_pending = app
        .account_backup_pending(identity.account_id())
        .map_err(|_| DesktopStateError::BackupProjection)?;
    let mut snapshot = map_projection(
        identity,
        projection,
        devices,
        details,
        is_admin,
        friend_invite,
        backup_pending,
        pairing_approval,
        pairing_invitation,
    );
    // #182: the one-line "Older messages aren't on this device" hint reads this mark.
    snapshot.restored_at_ms = app.account_restored_at_ms();
    // account_restore_status corroborates retrying against the actual live App
    // driver/service registration. A retained journal alone is never a retry.
    snapshot.mailbox_recovery = app
        .account_restore_status()
        .map_err(|_| DesktopStateError::StateUnavailable)?
        .filter(|status| {
            status.phase != hub_app::AccountRestorePhase::Ready
                && status.account_id == identity.account_id()
                && status.device_id == identity.device_id()
                && status.device_generation == identity.device_generation()
                && status.endpoint_id == identity.iroh_endpoint_id()
        })
        .map(|status| MailboxRecoverySnapshot {
            retrying: status.retrying,
            reason: status.reason.map(account_restore_reason_code),
        });
    Ok(snapshot)
}

#[allow(clippy::too_many_arguments)]
fn map_projection(
    identity: LocalIdentity,
    projection: AccountProjection,
    devices: AccountDeviceList,
    details: Vec<DeviceDetails>,
    is_admin: bool,
    friend_invite: Option<String>,
    backup_pending: bool,
    pairing_approval: Option<ApproverComparisonSnapshot>,
    pairing_invitation: Option<crate::state::PairingInvitationSnapshot>,
) -> ReadyAccountSnapshot {
    ReadyAccountSnapshot {
        account_id: encode_id(identity.account_id().as_bytes()),
        device_id: encode_id(identity.device_id().as_bytes()),
        device_generation: identity.device_generation(),
        profile: projection.profile.map(|profile| ProfileSnapshot {
            display_name: profile.display_name,
            about: profile.about,
            status: profile.status,
            has_avatar: profile.has_avatar,
            photo_hash: profile.photo_hash.map(|hash| encode_id(&hash)),
            banner: profile.banner,
            automated: profile.automated,
            ai_operated: profile.ai_operated,
            revision: profile.revision,
            accepts_pokes: profile.accepts_pokes,
        }),
        friend_invite,
        restored_at_ms: None,
        contacts: projection
            .contacts
            .into_iter()
            .map(|contact| ContactSnapshot {
                account_id: encode_id(contact.account_id.as_bytes()),
                state: match contact.state {
                    AccountContactState::Restoring => ContactSnapshotState::Restoring,
                    AccountContactState::Pending => ContactSnapshotState::Pending,
                    AccountContactState::Ignored => ContactSnapshotState::Ignored,
                    AccountContactState::Accepted => ContactSnapshotState::Accepted,
                    AccountContactState::Blocked => ContactSnapshotState::Blocked,
                },
                request_id: contact
                    .request_id
                    .map(|request_id| encode_id(request_id.as_bytes())),
                profile: contact.profile.map(|profile| ContactProfileSnapshot {
                    display_name: profile.display_name,
                    about: profile.about,
                    status: profile.status,
                    has_avatar: profile.has_avatar,
                    photo_hash: profile.photo_hash.map(|hash| encode_id(&hash)),
                    banner: profile.banner,
                    automated: profile.automated,
                    ai_operated: profile.ai_operated,
                    revision: profile.revision,
                    accepts_pokes: profile.accepts_pokes,
                }),
                can_accept: contact.can_accept,
                can_ignore: contact.can_ignore,
                can_block: contact.can_block,
            })
            .collect(),
        devices: DeviceListSnapshot {
            manifest_id: encode_id(devices.manifest_id.as_bytes()),
            items: devices
                .devices
                .into_iter()
                .zip(details)
                .map(|(device, details)| DeviceSnapshot {
                    device_id: encode_id(device.device_id.as_bytes()),
                    device_generation: device.device_generation,
                    status: match device.status {
                        DeviceAuthorityStatus::Active => DeviceStatusSnapshot::Active,
                        DeviceAuthorityStatus::Pending => DeviceStatusSnapshot::Pending,
                        DeviceAuthorityStatus::Revoked => DeviceStatusSnapshot::Revoked,
                        DeviceAuthorityStatus::Conflict => DeviceStatusSnapshot::Conflict,
                        DeviceAuthorityStatus::Inactive => DeviceStatusSnapshot::Inactive,
                    },
                    is_local: device.is_local,
                    iroh_endpoint_id: device.iroh_endpoint_id.map(|id| encode_id(id.as_bytes())),
                    name: details.name,
                    platform: details.platform,
                    added_at_ms: details.added_at_ms,
                    last_active_at_ms: details.last_active_at_ms,
                    unused: details.unused,
                    unseen_since_restore: details.unseen_since_restore,
                    inactive: details.inactive,
                    removal: details.removal.map(DeviceRemoval::as_str),
                })
                .collect(),
        },
        is_admin,
        backup_pending,
        pairing_approval,
        pairing_invitation,
        mailbox_recovery: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_contact_action_eligibility_with_camel_case_keys() {
        let snapshot = ContactSnapshot {
            account_id: "peer".to_owned(),
            state: ContactSnapshotState::Pending,
            request_id: Some("request".to_owned()),
            profile: None,
            can_accept: true,
            can_ignore: true,
            can_block: true,
        };
        let value = serde_json::to_value(snapshot).unwrap();
        assert_eq!(value["canAccept"], true);
        assert_eq!(value["canIgnore"], true);
        assert_eq!(value["canBlock"], true);
        assert!(value.get("can_accept").is_none());
    }

    fn device(details: DeviceDetails) -> DeviceSnapshot {
        DeviceSnapshot {
            device_id: "ab".repeat(32),
            device_generation: 2,
            status: DeviceStatusSnapshot::Active,
            is_local: details.name.is_some(),
            iroh_endpoint_id: None,
            name: details.name,
            platform: details.platform,
            added_at_ms: details.added_at_ms,
            last_active_at_ms: details.last_active_at_ms,
            unused: details.unused,
            unseen_since_restore: details.unseen_since_restore,
            inactive: details.inactive,
            removal: details.removal.map(DeviceRemoval::as_str),
        }
    }

    #[test]
    fn serializes_a_devices_details_with_camel_case_keys() {
        let value = serde_json::to_value(device(DeviceDetails {
            name: Some("CANER-PC".to_owned()),
            platform: Some("windows".to_owned()),
            added_at_ms: Some(1_000),
            last_active_at_ms: Some(2_000),
            unseen_since_restore: true,
            ..DeviceDetails::default()
        }))
        .unwrap();
        assert_eq!(value["name"], "CANER-PC");
        assert_eq!(value["platform"], "windows");
        assert_eq!(value["addedAtMs"], 1_000);
        assert_eq!(value["lastActiveAtMs"], 2_000);
        assert_eq!(value["unseenSinceRestore"], true);
        assert!(value.get("added_at_ms").is_none());
        assert!(value.get("last_active_at_ms").is_none());
    }

    /// #180: a background removal's state reads in the device list.
    #[test]
    fn a_background_removal_serializes_where_it_stands() {
        for (removal, expected) in [
            (DeviceRemoval::Removing, "removing"),
            (DeviceRemoval::Publishing, "publishing"),
            (DeviceRemoval::Failed, "failed"),
        ] {
            let value = serde_json::to_value(device(DeviceDetails {
                removal: Some(removal),
                ..DeviceDetails::default()
            }))
            .unwrap();
            assert_eq!(value["removal"], expected);
        }
    }

    #[test]
    fn a_device_with_nothing_known_carries_nulls_not_missing_keys() {
        let value = serde_json::to_value(device(DeviceDetails::default())).unwrap();
        for key in ["name", "platform", "addedAtMs", "lastActiveAtMs", "removal"] {
            assert!(
                value.get(key).is_some_and(serde_json::Value::is_null),
                "{key}"
            );
        }
    }
}

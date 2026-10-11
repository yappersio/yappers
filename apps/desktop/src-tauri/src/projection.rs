use hub_app::{
    AccountContactState, AccountDevice, AccountDeviceList, AccountProjection,
    DeviceAuthorityStatus, HubApp,
};
use hub_core::limits::PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS;
use hub_store::LocalIdentity;
use serde::Serialize;

use crate::state::{DesktopStateError, DeviceBook, DeviceDetails, encode_id};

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
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxRecoverySnapshot {
    pub retrying: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSnapshot {
    display_name: String,
    about: Option<String>,
    status: Option<String>,
    has_avatar: bool,
    banner: Option<String>,
    revision: u64,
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
    banner: Option<String>,
    revision: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ContactSnapshotState {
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
    /// SW-17: this machine approved the device more than a pairing wait ago and has no sign of it
    /// since: it never finished pairing (see [`never_connected`]).
    never_connected: bool,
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
) -> Result<ReadyAccountSnapshot, DesktopStateError> {
    let projection = app
        .project_ready_account(identity.account_id(), now_ms)
        .map_err(|error| DesktopStateError::AccountProjection(Box::new(error)))?;
    let devices = projection.devices;
    let unseen = projection.unseen_devices;
    let projection = projection.account;
    // A ready account with no record of this device is one created, imported or paired just now.
    device_book.note_added(
        &encode_id(identity.device_id().as_bytes()),
        identity.device_generation(),
        now_ms,
    );
    // SW-17: a device the account projection shows seen is booked seen, for good: the run's
    // contacts behind it are RAM facts.
    for device in devices.devices.iter().filter(|device| {
        device.status == DeviceAuthorityStatus::Active
            && !device.is_local
            && !unseen.contains(&(device.device_id, device.device_generation))
    }) {
        device_book.note_seen(
            &encode_id(device.device_id.as_bytes()),
            device.device_generation,
            now_ms,
        );
    }
    let details: Vec<DeviceDetails> = devices
        .devices
        .iter()
        .map(|device| {
            device_book.details(
                &encode_id(device.device_id.as_bytes()),
                device.device_generation,
                device.is_local,
                now_ms,
            )
        })
        .collect();
    let is_admin = app
        .has_local_root(identity.account_id())
        .map_err(|_| DesktopStateError::DeviceProjection)?;
    let backup_pending = app
        .account_backup_pending(identity.account_id())
        .map_err(|_| DesktopStateError::BackupProjection)?;
    let never_connected: Vec<bool> = devices
        .devices
        .iter()
        .zip(&details)
        .map(|(device, details)| {
            let device_unseen = unseen.contains(&(device.device_id, device.device_generation));
            never_connected(device, device_unseen, details, now_ms)
        })
        .collect();
    let mut snapshot = map_projection(
        identity,
        projection,
        devices,
        details,
        &never_connected,
        is_admin,
        friend_invite,
        backup_pending,
    );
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
        });
    Ok(snapshot)
}

/// SW-17: whether the device list marks a device "Never connected": an active device of
/// another machine that this machine started approving more than the joiner's pairing wait ago
/// (`approved_at_ms`, booked before the approval commits), that this machine never saw holding
/// its credentials (`seen_at_ms`), and of which the account projection has no sign now
/// (`unseen`). Only the approving machine judges: the new device acknowledges its install to it
/// and catches up from it, while another device of the account may just never have been online
/// at the same time as the new one. A pairing in progress is never marked, nor a device
/// approved before the book recorded approvals.
fn never_connected(
    device: &AccountDevice,
    unseen: bool,
    details: &DeviceDetails,
    now_ms: u64,
) -> bool {
    device.status == DeviceAuthorityStatus::Active
        && !device.is_local
        && unseen
        && details.seen_at_ms.is_none()
        && details.approved_at_ms.is_some_and(|approved_at_ms| {
            now_ms.saturating_sub(approved_at_ms) >= PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS
        })
}

#[allow(clippy::too_many_arguments)]
fn map_projection(
    identity: LocalIdentity,
    projection: AccountProjection,
    devices: AccountDeviceList,
    details: Vec<DeviceDetails>,
    never_connected: &[bool],
    is_admin: bool,
    friend_invite: Option<String>,
    backup_pending: bool,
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
            banner: profile.banner,
            revision: profile.revision,
        }),
        friend_invite,
        contacts: projection
            .contacts
            .into_iter()
            .map(|contact| ContactSnapshot {
                account_id: encode_id(contact.account_id.as_bytes()),
                state: match contact.state {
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
                    banner: profile.banner,
                    revision: profile.revision,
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
                .zip(never_connected.iter().copied())
                .map(|((device, details), never_connected)| DeviceSnapshot {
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
                    never_connected,
                })
                .collect(),
        },
        is_admin,
        backup_pending,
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
            never_connected: false,
        }
    }

    fn account_device(status: DeviceAuthorityStatus, is_local: bool) -> AccountDevice {
        AccountDevice {
            device_id: hub_core::ids::DeviceId::from_bytes([7; 32]),
            device_generation: 1,
            status,
            is_local,
            iroh_endpoint_id: None,
        }
    }

    #[test]
    fn only_an_unseen_device_approved_here_a_pairing_wait_ago_is_never_connected() {
        let approved_at = 1_000_000;
        let waited = approved_at + PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS;
        let approved = DeviceDetails {
            added_at_ms: Some(approved_at),
            approved_at_ms: Some(approved_at),
            ..DeviceDetails::default()
        };
        let active = account_device(DeviceAuthorityStatus::Active, false);
        assert!(never_connected(&active, true, &approved, waited));
        // A pairing still within the joiner's wait is never marked.
        assert!(!never_connected(&active, true, &approved, waited - 1));
        // A device the projection sees now, or that this machine saw once.
        assert!(!never_connected(&active, false, &approved, waited));
        let seen_once = DeviceDetails {
            seen_at_ms: Some(approved_at + 1),
            ..approved.clone()
        };
        assert!(!never_connected(&active, true, &seen_once, waited));
        // One this machine did not approve: another machine's, or one booked before approvals were.
        let added_only = DeviceDetails {
            added_at_ms: Some(approved_at),
            ..DeviceDetails::default()
        };
        assert!(!never_connected(&active, true, &added_only, waited));
        // This device, a removed one.
        assert!(!never_connected(
            &account_device(DeviceAuthorityStatus::Active, true),
            true,
            &approved,
            waited
        ));
        assert!(!never_connected(
            &account_device(DeviceAuthorityStatus::Revoked, false),
            true,
            &approved,
            waited
        ));
    }

    #[test]
    fn serializes_never_connected_in_camel_case() {
        let mut snapshot = device(DeviceDetails::default());
        snapshot.never_connected = true;
        let value = serde_json::to_value(snapshot).unwrap();
        assert_eq!(value["neverConnected"], true);
    }

    #[test]
    fn serializes_a_devices_details_with_camel_case_keys() {
        let value = serde_json::to_value(device(DeviceDetails {
            name: Some("CANER-PC".to_owned()),
            platform: Some("windows".to_owned()),
            added_at_ms: Some(1_000),
            last_active_at_ms: Some(2_000),
            ..DeviceDetails::default()
        }))
        .unwrap();
        assert_eq!(value["name"], "CANER-PC");
        assert_eq!(value["platform"], "windows");
        assert_eq!(value["addedAtMs"], 1_000);
        assert_eq!(value["lastActiveAtMs"], 2_000);
        assert!(value.get("added_at_ms").is_none());
        assert!(value.get("last_active_at_ms").is_none());
    }

    #[test]
    fn a_device_with_nothing_known_carries_nulls_not_missing_keys() {
        let value = serde_json::to_value(device(DeviceDetails::default())).unwrap();
        for key in ["name", "platform", "addedAtMs", "lastActiveAtMs"] {
            assert!(
                value.get(key).is_some_and(serde_json::Value::is_null),
                "{key}"
            );
        }
    }
}

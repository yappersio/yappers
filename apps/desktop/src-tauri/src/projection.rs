use hub_app::{
    AccountContactState, AccountDeviceList, AccountProjection, DeviceAuthorityStatus, HubApp,
};
use hub_store::LocalIdentity;
use serde::Serialize;

use crate::state::{DesktopStateError, encode_id};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyAccountSnapshot {
    pub account_id: String,
    pub device_id: String,
    pub device_generation: u32,
    pub profile: Option<ProfileSnapshot>,
    pub friend_code: Option<String>,
    pub contacts: Vec<ContactSnapshot>,
    pub devices: DeviceListSnapshot,
    pub is_admin: bool,
    pub backup_pending: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSnapshot {
    display_name: String,
    about: Option<String>,
    status: Option<String>,
    has_avatar: bool,
    revision: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactSnapshot {
    account_id: String,
    state: ContactSnapshotState,
    request_id: Option<String>,
    profile: Option<ContactProfileSnapshot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactProfileSnapshot {
    display_name: String,
    about: Option<String>,
    status: Option<String>,
    has_avatar: bool,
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
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum DeviceStatusSnapshot {
    Active,
    Revoked,
    Conflict,
    Inactive,
}

pub fn ready_account_snapshot(
    app: &HubApp,
    identity: LocalIdentity,
    now_ms: u64,
    friend_code_published: bool,
) -> Result<ReadyAccountSnapshot, DesktopStateError> {
    let projection = app
        .project_account(identity.account_id(), now_ms)
        .map_err(|_| DesktopStateError::AccountProjection)?;
    let devices = app
        .devices()
        .list()
        .map_err(|_| DesktopStateError::DeviceProjection)?;
    if projection
        .manifest_id
        .is_some_and(|manifest_id| manifest_id != devices.manifest_id)
    {
        return Err(DesktopStateError::DeviceProjection);
    }
    let is_admin = app
        .has_local_root(identity.account_id())
        .map_err(|_| DesktopStateError::DeviceProjection)?;
    let backup_pending = app
        .account_backup_pending(identity.account_id())
        .map_err(|_| DesktopStateError::BackupProjection)?;
    Ok(map_projection(
        identity,
        projection,
        devices,
        is_admin,
        friend_code_published,
        backup_pending,
    ))
}

fn map_projection(
    identity: LocalIdentity,
    projection: AccountProjection,
    devices: AccountDeviceList,
    is_admin: bool,
    friend_code_published: bool,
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
            revision: profile.revision,
        }),
        friend_code: if friend_code_published {
            projection.friend_code
        } else {
            None
        },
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
                    revision: profile.revision,
                }),
            })
            .collect(),
        devices: DeviceListSnapshot {
            manifest_id: encode_id(devices.manifest_id.as_bytes()),
            items: devices
                .devices
                .into_iter()
                .map(|device| DeviceSnapshot {
                    device_id: encode_id(device.device_id.as_bytes()),
                    device_generation: device.device_generation,
                    status: match device.status {
                        DeviceAuthorityStatus::Active => DeviceStatusSnapshot::Active,
                        DeviceAuthorityStatus::Revoked => DeviceStatusSnapshot::Revoked,
                        DeviceAuthorityStatus::Conflict => DeviceStatusSnapshot::Conflict,
                        DeviceAuthorityStatus::Inactive => DeviceStatusSnapshot::Inactive,
                    },
                    is_local: device.is_local,
                    iroh_endpoint_id: device.iroh_endpoint_id.map(|id| encode_id(id.as_bytes())),
                })
                .collect(),
        },
        is_admin,
        backup_pending,
    }
}

use hub_app::{AccountContactState, AccountProjection, HubApp};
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

pub fn ready_account_snapshot(
    app: &HubApp,
    identity: LocalIdentity,
    now_ms: u64,
    friend_code_published: bool,
) -> Result<ReadyAccountSnapshot, DesktopStateError> {
    let projection = app
        .project_account(identity.account_id(), now_ms)
        .map_err(|_| DesktopStateError::AccountProjection)?;
    Ok(map_projection(identity, projection, friend_code_published))
}

fn map_projection(
    identity: LocalIdentity,
    projection: AccountProjection,
    friend_code_published: bool,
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
    }
}

//! Reads this device's local storage into the shared accounting model.
//!
//! Attachments come from what the existing conversation readers already show
//! as available here, so the list never names a file this device cannot use.
//! Yapp state comes from the mini-app store, and device files (stickers,
//! cached profile photos and pack manifests) from the account's data folder.
//! A scope that cannot be read is skipped and marks the snapshot partial; no
//! single damaged Space hides the rest of the screen.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use hub_core::ids::AccountId;
use hub_crypto::DeviceKeyBundle;
use hub_store::WebxdcPlace;

use crate::{
    AccountContactState, HubApp, MAX_SHARED_CONTENT_PAGE, MessageHistoryError,
    ScopedAttachmentState, ScopedMessageCursor, ScopedSharedItem, SharedContentError,
    SharedContentKind, StorageScope, StorageSnapshot, StorageTarget, StorageYapp,
    account_projection::AccountProjectionError,
};

use super::model::{StorageFile, StorageKind};

/// The most attachment rows one snapshot lists. A device with more still gets
/// an accurate lower bound and `partial = true`.
pub const MAX_STORAGE_FILES: usize = 10_000;
/// The most Yapp instances one snapshot lists.
pub const MAX_STORAGE_YAPPS: usize = 1_000;
/// The most device files one snapshot lists.
pub const MAX_STORAGE_DEVICE_FILES: usize = 10_000;
const MAX_DEVICE_TREE_DEPTH: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum StorageScanError {
    #[error(transparent)]
    Projection(#[from] AccountProjectionError),
    #[error(transparent)]
    History(#[from] MessageHistoryError),
    #[error(transparent)]
    SharedContent(#[from] SharedContentError),
    #[error(transparent)]
    ScopedProjection(#[from] crate::ScopedProjectionError),
    #[error(transparent)]
    Unshare(#[from] hub_store::StorageUnshareStoreError),
    #[error(transparent)]
    Webxdc(#[from] hub_store::WebxdcStateError),
}

/// Every local file and Yapp state this device holds, with the accounting the
/// Settings screen, the server CLI and future MCP tools share.
pub fn storage_snapshot(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    account: AccountId,
    now_ms: u64,
) -> Result<StorageSnapshot, StorageScanError> {
    let mut files = Vec::new();
    let mut partial = false;
    let projection = app.project_account(account, now_ms)?;
    let mut names = std::collections::BTreeMap::new();
    for contact in &projection.contacts {
        names.insert(
            contact.account_id,
            contact
                .profile
                .as_ref()
                .map(|profile| profile.display_name.clone())
                .unwrap_or_else(|| short_account(contact.account_id)),
        );
    }

    for contact in projection
        .contacts
        .iter()
        .filter(|contact| contact.state == AccountContactState::Accepted)
    {
        if files.len() >= MAX_STORAGE_FILES {
            partial = true;
            break;
        }
        let peer = contact.account_id;
        let chat_name = names
            .get(&peer)
            .cloned()
            .unwrap_or_else(|| short_account(peer));
        let history = app.message_history();
        for kind in [SharedContentKind::Media, SharedContentKind::Files] {
            let mut before: Option<String> = None;
            loop {
                if files.len() >= MAX_STORAGE_FILES {
                    partial = true;
                    break;
                }
                let page = history.shared_content(
                    device,
                    account,
                    peer,
                    kind,
                    before.as_deref(),
                    MAX_SHARED_CONTENT_PAGE,
                )?;
                for entry in page.entries {
                    let crate::DirectMessageSharedItem::Attachment(attachment) = entry.item else {
                        continue;
                    };
                    if !attachment.available {
                        continue;
                    }
                    let own = entry.direction == hub_crypto::LocalMessageDirection::Outgoing;
                    files.push(StorageFile {
                        target: StorageTarget::Dm {
                            peer_account_id: peer,
                            delivery_id: entry.delivery_id,
                            content_id: attachment.content_id,
                        },
                        kind: StorageKind::Attachments,
                        scope: StorageScope::DirectMessage {
                            peer_account_id: peer,
                        },
                        chat_name: chat_name.clone(),
                        name: attachment.file_name,
                        media_type: attachment.media_type,
                        bytes: attachment.plaintext_bytes,
                        last_used_at_ms: entry.created_at_ms,
                        own_upload: own,
                        // A DM file is the last copy this list knows of: the
                        // sender may be gone, and the peer may still need it.
                        last_known_holder: true,
                        unshared: app.store().storage_unshare().blocks(
                            attachment.content_id,
                            Some(hub_store::StorageUnshareTarget::DirectMessage(peer)),
                        )?,
                        removable: true,
                    });
                }
                before = page.next_before;
                if before.is_none() {
                    break;
                }
            }
        }
    }

    let rooms = app.scoped_rooms();
    let spaces = rooms.list_spaces()?;
    for space in spaces {
        if files.len() >= MAX_STORAGE_FILES {
            partial = true;
            break;
        }
        let channels = match rooms.channels(space.room_id) {
            Ok(channels) => channels,
            Err(_) => {
                partial = true;
                continue;
            }
        };
        for channel in channels.into_iter().filter(|channel| {
            channel.channel_type == hub_core::room_scoped_control::RoomChannelType::TEXT
        }) {
            let mut cursor: Option<ScopedMessageCursor> = None;
            loop {
                if files.len() >= MAX_STORAGE_FILES {
                    partial = true;
                    break;
                }
                let page = match crate::scoped_channel_shared_content(
                    app,
                    device,
                    space.room_id,
                    channel.channel_id,
                    SharedContentKind::Media,
                    cursor,
                    MAX_SHARED_CONTENT_PAGE,
                ) {
                    Ok(page) => page,
                    Err(_) => {
                        partial = true;
                        break;
                    }
                };
                for entry in page.entries {
                    let ScopedSharedItem::Attachment(file) = entry.item else {
                        continue;
                    };
                    if file.state != ScopedAttachmentState::Available {
                        continue;
                    }
                    let own = file.origin_account_id == Some(account);
                    files.push(StorageFile {
                        target: StorageTarget::Space {
                            room_id: space.room_id,
                            channel_id: channel.channel_id,
                            message_operation_id: entry.create_operation_id,
                            origin_operation_id: file.origin_operation_id,
                            content_id: file.content_id,
                        },
                        kind: StorageKind::Attachments,
                        scope: StorageScope::Space {
                            room_id: space.room_id,
                        },
                        chat_name: format!("{} · {}", space.name.as_str(), channel.name.as_str()),
                        name: file.file_name,
                        media_type: file.media_type,
                        bytes: file.plaintext_bytes,
                        last_used_at_ms: entry.created_at_ms,
                        own_upload: own,
                        last_known_holder: own,
                        unshared: app.store().storage_unshare().blocks(
                            file.content_id,
                            Some(hub_store::StorageUnshareTarget::Space(space.room_id)),
                        )?,
                        removable: true,
                    });
                }
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            let mut cursor: Option<ScopedMessageCursor> = None;
            loop {
                if files.len() >= MAX_STORAGE_FILES {
                    partial = true;
                    break;
                }
                let page = match crate::scoped_channel_shared_content(
                    app,
                    device,
                    space.room_id,
                    channel.channel_id,
                    SharedContentKind::Files,
                    cursor,
                    MAX_SHARED_CONTENT_PAGE,
                ) {
                    Ok(page) => page,
                    Err(_) => {
                        partial = true;
                        break;
                    }
                };
                for entry in page.entries {
                    let ScopedSharedItem::Attachment(file) = entry.item else {
                        continue;
                    };
                    if file.state != ScopedAttachmentState::Available {
                        continue;
                    }
                    let own = file.origin_account_id == Some(account);
                    files.push(StorageFile {
                        target: StorageTarget::Space {
                            room_id: space.room_id,
                            channel_id: channel.channel_id,
                            message_operation_id: entry.create_operation_id,
                            origin_operation_id: file.origin_operation_id,
                            content_id: file.content_id,
                        },
                        kind: StorageKind::Attachments,
                        scope: StorageScope::Space {
                            room_id: space.room_id,
                        },
                        chat_name: format!("{} · {}", space.name.as_str(), channel.name.as_str()),
                        name: file.file_name,
                        media_type: file.media_type,
                        bytes: file.plaintext_bytes,
                        last_used_at_ms: entry.created_at_ms,
                        own_upload: own,
                        last_known_holder: own,
                        unshared: app.store().storage_unshare().blocks(
                            file.content_id,
                            Some(hub_store::StorageUnshareTarget::Space(space.room_id)),
                        )?,
                        removable: true,
                    });
                }
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
        }
    }

    // A bundle is an attachment of its message, listed with the files when this device holds
    // it; each Yapp row shows its share of the bundles it runs from.
    let held_bundles: std::collections::BTreeMap<hub_core::ids::ContentId, u64> = files
        .iter()
        .filter_map(|file| match file.target {
            StorageTarget::Dm { content_id, .. } | StorageTarget::Space { content_id, .. } => {
                Some((content_id, file.bytes))
            }
            StorageTarget::Local { .. } => None,
        })
        .collect();
    let webxdc = app.store().webxdc_state();
    let instances = webxdc.instances(account)?;
    let mut bundle_users = std::collections::BTreeMap::new();
    for instance in &instances {
        *bundle_users
            .entry(instance.bundle.content_id)
            .or_insert(0_u64) += 1;
    }
    let mut place_names = std::collections::BTreeMap::new();
    let mut yapps = Vec::new();
    for instance in instances {
        // Empty message records must not use up the snapshot's row budget.
        let local = webxdc.local_bytes(account, &instance)?;
        if local.total() == 0 {
            continue;
        }
        if yapps.len() >= MAX_STORAGE_YAPPS {
            partial = true;
            break;
        }
        let bundle_bytes = held_bundles
            .get(&instance.bundle.content_id)
            .map_or(0, |bytes| {
                bytes
                    / bundle_users
                        .get(&instance.bundle.content_id)
                        .copied()
                        .unwrap_or(1)
            });
        let (scope, chat_name) = match instance.place {
            WebxdcPlace::Dm { peer, .. } => (
                StorageScope::DirectMessage {
                    peer_account_id: peer,
                },
                names
                    .get(&peer)
                    .cloned()
                    .unwrap_or_else(|| short_account(peer)),
            ),
            WebxdcPlace::Channel {
                room_id,
                channel_id,
                ..
            }
            | WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                ..
            } => (
                StorageScope::Space { room_id },
                place_names
                    .entry((room_id, channel_id))
                    .or_insert_with(
                        || match rooms.yapp_place_names(room_id, channel_id, account) {
                            Some((space, Some(channel))) => format!("{space} · #{channel}"),
                            Some((group, None)) => group,
                            None => {
                                format!("{} · {}", short_room(room_id), short_channel(channel_id))
                            }
                        },
                    )
                    .clone(),
            ),
        };
        let hosted = webxdc.is_hosted(account, &instance.instance)?;
        yapps.push(StorageYapp {
            instance: instance.instance,
            name: instance.manifest_name,
            icon_hash: instance.icon_hash,
            context: instance.place.into(),
            scope,
            chat_name,
            bytes: local.total(),
            state_bytes: local.state,
            web_storage_bytes: local.web_storage,
            bundle_bytes,
            created_at_ms: instance.created_at_ms,
            last_opened_at_ms: webxdc.opened_at(account, &instance.instance)?,
            hosted,
        });
    }

    let root = app.data_dir();
    partial |= scan_tree(
        &mut files,
        &root.join(crate::STICKER_DIRECTORY),
        crate::STICKER_DIRECTORY,
        StorageKind::Stickers,
    );
    partial |= scan_tree(
        &mut files,
        &root.join("profile-photos"),
        "profile-photos",
        StorageKind::AvatarsCovers,
    );
    partial |= scan_tree(
        &mut files,
        &root.join(crate::PACK_MANIFEST_DIRECTORY),
        crate::PACK_MANIFEST_DIRECTORY,
        StorageKind::Caches,
    );

    Ok(StorageSnapshot::from_parts(files, yapps, partial))
}

/// Reads one device folder into `files`; `true` when a bound cut the walk.
fn scan_tree(
    files: &mut Vec<StorageFile>,
    root: &Path,
    relative_root: &str,
    kind: StorageKind,
) -> bool {
    let mut paths = Vec::new();
    collect_files(root, 0, &mut paths);
    let mut partial = false;
    for path in paths {
        if files.len() >= MAX_STORAGE_FILES.saturating_add(MAX_STORAGE_DEVICE_FILES) {
            partial = true;
            break;
        }
        let Ok(metadata) = path.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .ok()
            .map(|path| {
                format!(
                    "{relative_root}/{}",
                    path.to_string_lossy().replace('\\', "/")
                )
            })
            .unwrap_or_else(|| relative_root.to_owned());
        files.push(StorageFile {
            target: StorageTarget::Local {
                relative_path: relative,
            },
            kind,
            scope: StorageScope::Device,
            chat_name: "This device".to_owned(),
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| relative_root.to_owned()),
            media_type: String::new(),
            bytes: metadata.len(),
            last_used_at_ms: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |elapsed| elapsed.as_millis() as u64),
            own_upload: true,
            last_known_holder: true,
            unshared: false,
            removable: false,
        });
    }
    partial
}

fn collect_files(root: &Path, depth: usize, paths: &mut Vec<PathBuf>) {
    if depth > MAX_DEVICE_TREE_DEPTH || paths.len() >= MAX_STORAGE_DEVICE_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if paths.len() >= MAX_STORAGE_DEVICE_FILES {
            return;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_files(&path, depth + 1, paths);
        } else if file_type.is_file() {
            paths.push(path);
        }
    }
}

fn short_account(account: AccountId) -> String {
    short_hex(account.as_bytes())
}
fn short_room(room_id: hub_core::ids::RoomId) -> String {
    short_hex(room_id.as_bytes())
}
fn short_channel(channel_id: hub_core::ids::RoomChannelId) -> String {
    short_hex(channel_id.as_bytes())
}
fn short_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&bytes[..4])
}

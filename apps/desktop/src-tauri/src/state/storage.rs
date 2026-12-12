//! Settings > Storage: the device view of the one storage core, plus the
//! commands that delete, unshare and prune exactly the rows it listed.

use hub_app::{
    StorageFile, StorageKind, StoragePrune, StorageScope, StorageSnapshot, StorageTarget,
    prune_candidates,
};
use hub_core::ids::{AccountId, ContentId, DeliveryId, RoomChannelId, RoomId, RoomOperationId};
use hub_store::StorageUnshareTarget;
use serde::{Deserialize, Serialize};

use super::{
    DesktopState, DesktopStateError, LocalDeviceBinding,
    attachment_safety::ReceivedAttachmentExpectedMetadata, encode_id,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageSnapshotResponse {
    captured_at_ms: u64,
    total_bytes: u64,
    partial: bool,
    by_scope: Vec<StorageScopeUsageSnapshot>,
    by_kind: Vec<StorageKindUsageSnapshot>,
    files: Vec<StorageFileSnapshot>,
    yapps: Vec<StorageYappSnapshot>,
    unshared_scopes: Vec<String>,
    yapp_cleanup: YappCleanupSnapshot,
}

/// What the automatic Yapp data cleanup did since this app started.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct YappCleanupSnapshot {
    last_pass_at_ms: Option<u64>,
    freed_bytes: u64,
    cleaned: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageScopeUsageSnapshot {
    key: String,
    name: String,
    files: u64,
    bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageKindUsageSnapshot {
    kind: &'static str,
    files: u64,
    bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageFileSnapshot {
    key: String,
    scope_key: String,
    kind: &'static str,
    chat: String,
    name: String,
    media_type: String,
    bytes: u64,
    date_ms: u64,
    own_upload: bool,
    last_known_holder: bool,
    unshared: bool,
    removable: bool,
    can_delete: bool,
    needs_confirmation: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageYappSnapshot {
    instance: String,
    name: String,
    /// The icon hash its message names (lowercase hex), if any.
    icon_hash: Option<String>,
    /// `dm`, `channel` or `room`.
    context: &'static str,
    scope_key: String,
    chat: String,
    /// Local usage, including shared state that "Delete data" must keep.
    bytes: u64,
    state_bytes: u64,
    web_storage_bytes: u64,
    bundle_bytes: u64,
    created_at_ms: u64,
    last_opened_at_ms: Option<u64>,
    hosted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageYappDeleteInput {
    /// The instances (lowercase hex) whose local data goes; `all` takes every one listed.
    #[serde(default)]
    pub instances: Vec<String>,
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageYappDeleteResponse {
    pub cleared: u64,
    pub failed: u64,
    pub freed_bytes: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageDeleteItem {
    pub key: String,
    pub name: String,
    pub media_type: String,
    pub bytes: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageDeleteInput {
    pub items: Vec<StorageDeleteItem>,
    /// The person confirmed removing a last copy (their own upload, or a DM
    /// file the peer may still need).
    #[serde(default)]
    pub confirm_last_copy: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageDeleteResponse {
    pub removed: u64,
    pub failed: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageUnshareInput {
    /// `file` unshares one exact content id; `chat` unshares a DM or Space.
    pub kind: String,
    pub key: String,
    pub unshared: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoragePruneInput {
    /// Remove files unused for at least this long.
    pub older_than_age_ms: Option<u64>,
    /// Keep the matching files at or under this size, oldest first.
    pub target_bytes: Option<u64>,
    pub scope_key: Option<String>,
    pub kind: Option<String>,
    /// When set, the only channels (lowercase hex ids) whose files the prune counts or
    /// removes, besides files that name no channel: a bot's AI passes the channels it may use.
    /// A file whose content one left out also holds is never removed. The app passes none.
    #[serde(default)]
    pub only_channels: Option<Vec<String>>,
    /// Only report what would go: `removed` and `freed_bytes` count the
    /// matching files and nothing is deleted.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoragePruneResponse {
    pub removed: u64,
    pub failed: u64,
    pub freed_bytes: u64,
}

impl DesktopState {
    pub async fn storage_snapshot(&self) -> Result<StorageSnapshotResponse, DesktopStateError> {
        let device = self
            .bind_device_for_read(DesktopStateError::FriendNetworkUnavailable, || {
                DesktopStateError::StateUnavailable
            })
            .await?;
        let now_ms = super::now_ms();
        let identity = self
            .app
            .store()
            .local_identity()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .ok_or(DesktopStateError::StateUnavailable)?;
        let snapshot = hub_app::run_store_work(|| {
            hub_app::storage_snapshot(
                &self.app,
                device.signing_device(),
                identity.account_id(),
                now_ms,
            )
        })
        .map_err(|_| DesktopStateError::StateUnavailable)?;
        // A locked chat's files, names and Yapp state are the chat's content: they leave the list
        // (and so every total and every prune candidate) while its session is closed.
        let snapshot = StorageSnapshot::from_parts(
            snapshot
                .files
                .into_iter()
                .filter(|file| !self.storage_scope_blocked(file.scope))
                .collect(),
            snapshot
                .yapps
                .into_iter()
                .filter(|yapp| !self.storage_scope_blocked(yapp.scope))
                .collect(),
            snapshot.partial,
        );
        let unshared = self
            .app
            .store()
            .storage_unshare()
            .list()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .into_iter()
            .filter(|target| !self.storage_unshare_blocked(target))
            .map(encode_unshare_target)
            .collect();
        let cleanup = hub_app::yapp_cleanup_status(&self.app);
        let mut response = storage_response(snapshot, now_ms, unshared);
        response.yapp_cleanup = YappCleanupSnapshot {
            last_pass_at_ms: cleanup.last_pass_at_ms,
            freed_bytes: cleanup.freed_bytes,
            cleaned: cleanup.cleaned,
        };
        Ok(response)
    }

    /// Settings > Storage "Delete data": clears the listed Yapps' local data on this device
    /// (`hub_store::WebxdcStateRepository::clear_local_data`); the messages, their bundles and
    /// what other members hold stay. A Yapp of a locked chat is refused; one whose view is open
    /// is closed first by the caller.
    pub fn storage_yapp_delete(
        &self,
        instances: &[hub_core::webxdc::WebxdcInstanceId],
    ) -> Result<StorageYappDeleteResponse, &'static str> {
        let account = self.event_account_id().ok_or("storage_unavailable")?;
        let webxdc = self.app.store().webxdc_state();
        let mut records = Vec::with_capacity(instances.len());
        for instance in instances {
            let Some(record) = webxdc
                .instance(account, instance)
                .map_err(|_| "storage_unavailable")?
            else {
                continue;
            };
            if self.chat_lock_blocks(super::webxdc::webxdc_lock_target(&record)) {
                return Err("chat_locked");
            }
            records.push(record);
        }
        let mut response = StorageYappDeleteResponse {
            cleared: 0,
            failed: 0,
            freed_bytes: 0,
        };
        for record in records {
            match webxdc.clear_local_data(account, &record.instance) {
                Ok(cleared) if cleared.freed_bytes == 0 => {}
                Ok(cleared) => {
                    response.cleared += 1;
                    response.freed_bytes = response.freed_bytes.saturating_add(cleared.freed_bytes);
                }
                Err(error) => {
                    tracing::warn!(?error, "a Yapp's local data could not be cleared");
                    response.failed += 1;
                }
            }
        }
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(response)
    }

    /// Every Yapp of this account that "Delete all Yapp data" may clear: those of chats that are
    /// not locked now.
    pub fn storage_yapp_all(
        &self,
    ) -> Result<Vec<hub_core::webxdc::WebxdcInstanceId>, &'static str> {
        let account = self.event_account_id().ok_or("storage_unavailable")?;
        Ok(self
            .app
            .store()
            .webxdc_state()
            .instances(account)
            .map_err(|_| "storage_unavailable")?
            .into_iter()
            .filter(|record| !self.chat_lock_blocks(super::webxdc::webxdc_lock_target(record)))
            .map(|record| record.instance)
            .collect())
    }

    fn storage_scope_blocked(&self, scope: StorageScope) -> bool {
        match scope {
            StorageScope::DirectMessage { peer_account_id } => {
                self.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer_account_id))
            }
            StorageScope::Space { room_id } => {
                self.chat_lock_blocks(hub_store::ChatLockTarget::room(room_id))
            }
            StorageScope::Device => false,
        }
    }

    fn storage_key_blocked(&self, key: &StorageKey) -> bool {
        match key {
            StorageKey::Dm { peer, .. } => {
                self.chat_lock_blocks(hub_store::ChatLockTarget::dm(*peer))
            }
            StorageKey::Space { room, .. } => {
                self.chat_lock_blocks(hub_store::ChatLockTarget::room(*room))
            }
            StorageKey::Local => false,
        }
    }

    fn storage_unshare_blocked(&self, target: &StorageUnshareTarget) -> bool {
        match target {
            StorageUnshareTarget::DirectMessage(peer) => {
                self.chat_lock_blocks(hub_store::ChatLockTarget::dm(*peer))
            }
            StorageUnshareTarget::Space(room) => {
                self.chat_lock_blocks(hub_store::ChatLockTarget::room(*room))
            }
            StorageUnshareTarget::Content(_) => false,
        }
    }

    /// Deletes the listed local copies. A DM file or an own upload is a last
    /// copy; without `confirm_last_copy` nothing is removed and
    /// `storage_last_copy` is answered.
    pub async fn storage_delete(
        &self,
        binding: LocalDeviceBinding,
        input: StorageDeleteInput,
    ) -> Result<StorageDeleteResponse, &'static str> {
        if input.items.is_empty() || input.items.len() > 1_000 {
            return Err("storage_invalid_selection");
        }
        let mut targets = Vec::with_capacity(input.items.len());
        for item in &input.items {
            let key = parse_storage_key(&item.key)?;
            if self.storage_key_blocked(&key) {
                return Err("chat_locked");
            }
            if matches!(key, StorageKey::Dm { .. }) && !input.confirm_last_copy {
                return Err("storage_last_copy");
            }
            targets.push((key, item));
        }
        let mut removed = 0_u64;
        let mut failed = 0_u64;
        for (key, item) in targets {
            let (download, expected) = key.into_download(item)?;
            match self
                .remove_download(binding.clone(), download, expected, input.confirm_last_copy)
                .await
            {
                Ok(()) => removed += 1,
                Err("download_sent_by_you") if !input.confirm_last_copy => {
                    return Err("storage_last_copy");
                }
                Err(_) => failed += 1,
            }
        }
        Ok(StorageDeleteResponse { removed, failed })
    }

    pub async fn storage_unshare(&self, input: StorageUnshareInput) -> Result<(), &'static str> {
        let target = match input.kind.as_str() {
            "file" => StorageUnshareTarget::Content(parse_target_content(&input.key)?),
            "chat" => parse_scope_target(&input.key)?,
            _ => return Err("storage_invalid_selection"),
        };
        if self.storage_unshare_blocked(&target) {
            return Err("chat_locked");
        }
        self.app
            .store()
            .storage_unshare()
            .set(target, input.unshared)
            .map_err(|_| "storage_unavailable")?;
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }

    /// Removes what [`StoragePruneInput`] matches, oldest first, leaving every
    /// last copy; a dry run only counts it.
    pub async fn storage_prune(
        &self,
        binding: LocalDeviceBinding,
        input: StoragePruneInput,
    ) -> Result<StoragePruneResponse, &'static str> {
        let snapshot = self
            .storage_snapshot()
            .await
            .map_err(|_| "storage_unavailable")?;
        let now = super::now_ms();
        let filter = StoragePrune {
            older_than_ms: input.older_than_age_ms.map(|age| now.saturating_sub(age)),
            target_bytes: input.target_bytes,
            scope: input
                .scope_key
                .as_deref()
                .map(parse_storage_scope)
                .transpose()?,
            kind: input.kind.as_deref().map(parse_kind).transpose()?,
        };
        let mut source = snapshot_snapshot(snapshot);
        if let Some(only) = &input.only_channels {
            let allowed = |file: &StorageFile| match &file.target {
                StorageTarget::Space { channel_id, .. } => {
                    only.contains(&encode_id(channel_id.as_bytes()))
                }
                _ => true,
            };
            let content_of = |file: &StorageFile| match &file.target {
                StorageTarget::Space { content_id, .. } | StorageTarget::Dm { content_id, .. } => {
                    Some(*content_id)
                }
                StorageTarget::Local { .. } => None,
            };
            // A copy whose content a left-out channel's file also holds stays too.
            let held_outside: std::collections::BTreeSet<_> = source
                .files
                .iter()
                .filter(|file| !allowed(file))
                .filter_map(content_of)
                .collect();
            source.files.retain(|file| {
                allowed(file)
                    && content_of(file).is_none_or(|content| !held_outside.contains(&content))
            });
        }
        let candidates = prune_candidates(&source, filter);
        if input.dry_run {
            return Ok(prune_preview(&source, &candidates));
        }
        let mut removed = 0_u64;
        let mut failed = 0_u64;
        let mut freed_bytes = 0_u64;
        for index in candidates {
            let file = &source.files[index];
            let Ok(target) = parse_storage_key(&storage_key(file)) else {
                failed += 1;
                continue;
            };
            let item = StorageDeleteItem {
                key: storage_key(file),
                name: file.name.clone(),
                media_type: file.media_type.clone(),
                bytes: file.bytes,
            };
            let Ok((download, expected)) = target.into_download(&item) else {
                failed += 1;
                continue;
            };
            match self
                .remove_download(binding.clone(), download, expected, false)
                .await
            {
                Ok(()) => {
                    removed += 1;
                    freed_bytes = freed_bytes.saturating_add(file.bytes);
                }
                Err(_) => failed += 1,
            }
        }
        Ok(StoragePruneResponse {
            removed,
            failed,
            freed_bytes,
        })
    }
}

/// What a prune of `candidates` would remove, without removing anything.
fn prune_preview(source: &StorageSnapshot, candidates: &[usize]) -> StoragePruneResponse {
    StoragePruneResponse {
        removed: candidates.len() as u64,
        failed: 0,
        freed_bytes: candidates
            .iter()
            .map(|index| source.files[*index].bytes)
            .fold(0, u64::saturating_add),
    }
}

fn snapshot_snapshot(response: StorageSnapshotResponse) -> StorageSnapshot {
    let files = response
        .files
        .into_iter()
        .map(|file| StorageFile {
            target: parse_storage_key(&file.key)
                .ok()
                .and_then(|key| key.into_target().ok())
                .unwrap_or(StorageTarget::Local {
                    relative_path: String::new(),
                }),
            kind: parse_kind(file.kind).unwrap_or(StorageKind::Caches),
            scope: parse_storage_scope(&file.scope_key).unwrap_or(StorageScope::Device),
            chat_name: file.chat,
            name: file.name,
            media_type: file.media_type,
            bytes: file.bytes,
            last_used_at_ms: file.date_ms,
            own_upload: file.own_upload,
            last_known_holder: file.last_known_holder,
            unshared: file.unshared,
            removable: file.removable,
        })
        .collect();
    StorageSnapshot::from_parts(files, Vec::new(), response.partial)
}

fn storage_response(
    snapshot: StorageSnapshot,
    captured_at_ms: u64,
    unshared_scopes: Vec<String>,
) -> StorageSnapshotResponse {
    let by_scope = snapshot
        .by_scope
        .iter()
        .map(|row| StorageScopeUsageSnapshot {
            key: scope_key(row.scope),
            name: row.name.clone(),
            files: row.files,
            bytes: row.bytes,
        })
        .collect();
    let by_kind = snapshot
        .by_kind
        .iter()
        .map(|row| StorageKindUsageSnapshot {
            kind: kind_name(row.kind),
            files: row.files,
            bytes: row.bytes,
        })
        .collect();
    let files = snapshot
        .files
        .iter()
        .map(|file| StorageFileSnapshot {
            key: storage_key(file),
            scope_key: scope_key(file.scope),
            kind: kind_name(file.kind),
            chat: file.chat_name.clone(),
            name: file.name.clone(),
            media_type: file.media_type.clone(),
            bytes: file.bytes,
            date_ms: file.last_used_at_ms,
            own_upload: file.own_upload,
            last_known_holder: file.last_known_holder,
            unshared: file.unshared,
            removable: file.removable,
            can_delete: file.can_delete(false),
            needs_confirmation: file.removable && file.last_known_holder,
        })
        .collect();
    let yapps = snapshot
        .yapps
        .iter()
        .map(|yapp| StorageYappSnapshot {
            instance: data_encoding::HEXLOWER.encode(&yapp.instance),
            name: yapp.name.clone(),
            scope_key: scope_key(yapp.scope),
            chat: yapp.chat_name.clone(),
            icon_hash: yapp.icon_hash.map(|hash| encode_id(&hash)),
            context: match yapp.context {
                hub_app::StorageYappContext::Dm => "dm",
                hub_app::StorageYappContext::Channel => "channel",
                hub_app::StorageYappContext::AppRoom => "room",
            },
            bytes: yapp.bytes,
            state_bytes: yapp.state_bytes,
            web_storage_bytes: yapp.web_storage_bytes,
            bundle_bytes: yapp.bundle_bytes,
            created_at_ms: yapp.created_at_ms,
            last_opened_at_ms: yapp.last_opened_at_ms,
            hosted: yapp.hosted,
        })
        .collect();
    StorageSnapshotResponse {
        captured_at_ms,
        total_bytes: snapshot.total_bytes,
        partial: snapshot.partial,
        by_scope,
        by_kind,
        files,
        yapps,
        unshared_scopes,
        yapp_cleanup: YappCleanupSnapshot::default(),
    }
}

fn storage_key(file: &StorageFile) -> String {
    match &file.target {
        StorageTarget::Dm {
            peer_account_id,
            delivery_id,
            content_id,
        } => format!(
            "dm:{}:{}:{}",
            encode_id(peer_account_id.as_bytes()),
            encode_id(delivery_id.as_bytes()),
            encode_id(content_id.as_bytes())
        ),
        StorageTarget::Space {
            room_id,
            channel_id,
            message_operation_id,
            origin_operation_id,
            content_id,
        } => format!(
            "space:{}:{}:{}:{}:{}",
            encode_id(room_id.as_bytes()),
            encode_id(channel_id.as_bytes()),
            encode_id(message_operation_id.as_bytes()),
            encode_id(origin_operation_id.as_bytes()),
            encode_id(content_id.as_bytes())
        ),
        StorageTarget::Local { relative_path } => format!("local:{relative_path}"),
    }
}

fn scope_key(scope: StorageScope) -> String {
    match scope {
        StorageScope::Space { room_id } => format!("space:{}", encode_id(room_id.as_bytes())),
        StorageScope::DirectMessage { peer_account_id } => {
            format!("dm:{}", encode_id(peer_account_id.as_bytes()))
        }
        StorageScope::Device => "device".to_owned(),
    }
}

fn encode_unshare_target(target: StorageUnshareTarget) -> String {
    match target {
        StorageUnshareTarget::Content(content_id) => {
            format!("file:{}", encode_id(content_id.as_bytes()))
        }
        StorageUnshareTarget::DirectMessage(account_id) => {
            format!("dm:{}", encode_id(account_id.as_bytes()))
        }
        StorageUnshareTarget::Space(room_id) => {
            format!("space:{}", encode_id(room_id.as_bytes()))
        }
    }
}

enum StorageKey {
    Dm {
        peer: AccountId,
        delivery: DeliveryId,
        content: ContentId,
    },
    Space {
        room: RoomId,
        channel: RoomChannelId,
        message: RoomOperationId,
        origin: RoomOperationId,
        content: ContentId,
    },
    Local,
}

impl StorageKey {
    fn into_target(self) -> Result<StorageTarget, &'static str> {
        match self {
            Self::Dm {
                peer,
                delivery,
                content,
            } => Ok(StorageTarget::Dm {
                peer_account_id: peer,
                delivery_id: delivery,
                content_id: content,
            }),
            Self::Space {
                room,
                channel,
                message,
                origin,
                content,
            } => Ok(StorageTarget::Space {
                room_id: room,
                channel_id: channel,
                message_operation_id: message,
                origin_operation_id: origin,
                content_id: content,
            }),
            Self::Local => Err("storage_not_removable"),
        }
    }

    fn into_download(
        self,
        item: &StorageDeleteItem,
    ) -> Result<
        (
            hub_app::downloads::DownloadTarget,
            ReceivedAttachmentExpectedMetadata,
        ),
        &'static str,
    > {
        let expected = ReceivedAttachmentExpectedMetadata {
            file_name: item.name.clone(),
            media_type: item.media_type.clone(),
            plaintext_bytes: item.bytes,
        };
        match self {
            Self::Dm {
                peer,
                delivery,
                content,
            } => Ok((
                hub_app::downloads::DownloadTarget::Dm(peer, delivery, content),
                expected,
            )),
            Self::Space {
                room,
                channel,
                message,
                origin,
                content: _,
            } => Ok((
                hub_app::downloads::DownloadTarget::Space(room, channel, message, origin),
                expected,
            )),
            Self::Local => Err("storage_not_removable"),
        }
    }
}

fn parse_storage_key(key: &str) -> Result<StorageKey, &'static str> {
    let mut parts = key.split(':');
    match parts.next() {
        Some("dm") => {
            let peer = decode_32(parts.next().ok_or("storage_changed")?)?;
            let delivery = decode_16(parts.next().ok_or("storage_changed")?)?;
            let content = decode_32(parts.next().ok_or("storage_changed")?)?;
            if parts.next().is_some() {
                return Err("storage_changed");
            }
            Ok(StorageKey::Dm {
                peer: AccountId::from_bytes(peer),
                delivery: DeliveryId::from_bytes(delivery),
                content: ContentId::from_bytes(content),
            })
        }
        Some("space") => {
            let room = decode_32(parts.next().ok_or("storage_changed")?)?;
            let channel = decode_32(parts.next().ok_or("storage_changed")?)?;
            let message = decode_32(parts.next().ok_or("storage_changed")?)?;
            let origin = decode_32(parts.next().ok_or("storage_changed")?)?;
            let content = decode_32(parts.next().ok_or("storage_changed")?)?;
            if parts.next().is_some() {
                return Err("storage_changed");
            }
            Ok(StorageKey::Space {
                room: RoomId::from_bytes(room),
                channel: RoomChannelId::from_bytes(channel),
                message: RoomOperationId::from_bytes(message),
                origin: RoomOperationId::from_bytes(origin),
                content: ContentId::from_bytes(content),
            })
        }
        Some("local") => Ok(StorageKey::Local),
        _ => Err("storage_invalid_selection"),
    }
}

fn parse_target_content(key: &str) -> Result<ContentId, &'static str> {
    match parse_storage_key(key)? {
        StorageKey::Dm { content, .. } => Ok(content),
        StorageKey::Space { content, .. } => Ok(content),
        StorageKey::Local => Err("storage_invalid_selection"),
    }
}

fn parse_scope_target(key: &str) -> Result<StorageUnshareTarget, &'static str> {
    if let Some(id) = key.strip_prefix("dm:") {
        return decode_32(id)
            .map(|bytes| StorageUnshareTarget::DirectMessage(AccountId::from_bytes(bytes)));
    }
    if let Some(id) = key.strip_prefix("space:") {
        return decode_32(id).map(|bytes| StorageUnshareTarget::Space(RoomId::from_bytes(bytes)));
    }
    if let Some(id) = key.strip_prefix("file:") {
        return decode_32(id)
            .map(|bytes| StorageUnshareTarget::Content(ContentId::from_bytes(bytes)));
    }
    Err("storage_invalid_selection")
}

fn parse_storage_scope(key: &str) -> Result<StorageScope, &'static str> {
    if key == "device" {
        return Ok(StorageScope::Device);
    }
    match parse_scope_target(key)? {
        StorageUnshareTarget::DirectMessage(peer_account_id) => {
            Ok(StorageScope::DirectMessage { peer_account_id })
        }
        StorageUnshareTarget::Space(room_id) => Ok(StorageScope::Space { room_id }),
        StorageUnshareTarget::Content(_) => Err("storage_invalid_selection"),
    }
}

fn parse_kind(kind: &str) -> Result<StorageKind, &'static str> {
    match kind {
        "attachments" => Ok(StorageKind::Attachments),
        "stickers" => Ok(StorageKind::Stickers),
        "avatars_covers" => Ok(StorageKind::AvatarsCovers),
        "yapp_state" => Ok(StorageKind::YappState),
        "caches" => Ok(StorageKind::Caches),
        _ => Err("storage_invalid_selection"),
    }
}

fn kind_name(kind: StorageKind) -> &'static str {
    match kind {
        StorageKind::Attachments => "attachments",
        StorageKind::Stickers => "stickers",
        StorageKind::AvatarsCovers => "avatars_covers",
        StorageKind::YappState => "yapp_state",
        StorageKind::Caches => "caches",
    }
}

fn decode_16(text: &str) -> Result<[u8; 16], &'static str> {
    data_encoding::HEXLOWER
        .decode(text.as_bytes())
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("storage_changed")
}

fn decode_32(text: &str) -> Result<[u8; 32], &'static str> {
    data_encoding::HEXLOWER
        .decode(text.as_bytes())
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("storage_changed")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, bytes: u64, last_used_at_ms: u64, last_known_holder: bool) -> StorageFile {
        StorageFile {
            target: StorageTarget::Local {
                relative_path: name.to_owned(),
            },
            kind: StorageKind::Attachments,
            scope: StorageScope::Device,
            chat_name: String::new(),
            name: name.to_owned(),
            media_type: "application/octet-stream".to_owned(),
            bytes,
            last_used_at_ms,
            own_upload: false,
            last_known_holder,
            unshared: false,
            removable: true,
        }
    }

    #[test]
    fn a_dry_run_counts_what_a_prune_would_remove_and_never_a_last_copy() {
        let source = StorageSnapshot::from_parts(
            vec![
                file("old", 100, 10, false),
                file("mine", 1_000, 5, true),
                file("new", 50, 30, false),
            ],
            Vec::new(),
            false,
        );
        let candidates = prune_candidates(
            &source,
            StoragePrune {
                older_than_ms: Some(20),
                target_bytes: None,
                scope: None,
                kind: None,
            },
        );
        let preview = prune_preview(&source, &candidates);
        assert_eq!(
            (preview.removed, preview.failed, preview.freed_bytes),
            (1, 0, 100)
        );
        let everything = prune_candidates(
            &source,
            StoragePrune {
                older_than_ms: None,
                target_bytes: Some(0),
                scope: None,
                kind: None,
            },
        );
        assert_eq!(prune_preview(&source, &everything).freed_bytes, 150);
    }

    #[test]
    fn the_dry_run_flag_is_optional_on_the_wire() {
        let input: StoragePruneInput = serde_json::from_str(
            r#"{"olderThanAgeMs":1,"targetBytes":null,"scopeKey":null,"kind":null}"#,
        )
        .unwrap();
        assert!(!input.dry_run);
        let input: StoragePruneInput = serde_json::from_str(
            r#"{"olderThanAgeMs":null,"targetBytes":0,"scopeKey":null,"kind":null,"dryRun":true}"#,
        )
        .unwrap();
        assert!(input.dry_run);
    }
}

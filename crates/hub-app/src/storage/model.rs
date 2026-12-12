//! Local storage accounting shared by the app, the server CLI and future MCP
//! storage tools.
//!
//! The model is deliberately independent of the screens that show it: a
//! snapshot is assembled from files and Yapp state this device holds, then the
//! same rules decide what may be deleted, what may be evicted and what a prune
//! would remove. Last-copy protection lives here so no front end can
//! accidentally bypass it.

use hub_core::ids::{AccountId, ContentId, DeliveryId, RoomChannelId, RoomId, RoomOperationId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StorageKind {
    Attachments,
    Stickers,
    AvatarsCovers,
    YappState,
    Caches,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StorageScope {
    Space { room_id: RoomId },
    DirectMessage { peer_account_id: AccountId },
    Device,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageTarget {
    Dm {
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        content_id: ContentId,
    },
    Space {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
        content_id: ContentId,
    },
    Local {
        relative_path: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageFile {
    pub target: StorageTarget,
    pub kind: StorageKind,
    pub scope: StorageScope,
    pub chat_name: String,
    pub name: String,
    pub media_type: String,
    pub bytes: u64,
    pub last_used_at_ms: u64,
    pub own_upload: bool,
    /// This device is the last holder the app knows of: the user's own upload,
    /// or a DM file the peer may still need. Removing it needs an explicit
    /// confirmation.
    pub last_known_holder: bool,
    pub unshared: bool,
    pub removable: bool,
}

impl StorageFile {
    #[must_use]
    pub const fn can_delete(&self, confirm_last_copy: bool) -> bool {
        self.removable && (!self.last_known_holder || confirm_last_copy)
    }

    #[must_use]
    pub const fn counts_for_auto_eviction(&self) -> bool {
        self.removable && !self.own_upload && !self.last_known_holder
    }
}

/// Where a Yapp instance lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageYappContext {
    Dm,
    /// A group or Space text channel, or a thread in one.
    Channel,
    /// A Space app room.
    AppRoom,
}

impl From<hub_store::WebxdcPlace> for StorageYappContext {
    fn from(place: hub_store::WebxdcPlace) -> Self {
        match place {
            hub_store::WebxdcPlace::Dm { .. } => Self::Dm,
            hub_store::WebxdcPlace::Channel { .. } => Self::Channel,
            hub_store::WebxdcPlace::AppRoom { .. } => Self::AppRoom,
        }
    }
}

/// One Yapp instance's data on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageYapp {
    pub instance: [u8; 16],
    pub name: String,
    /// The hash of the icon its message names, if any (`webxdc_icon` reads it).
    pub icon_hash: Option<[u8; 32]>,
    pub context: StorageYappContext,
    pub scope: StorageScope,
    pub chat_name: String,
    /// Local usage including protected shared state. The bundle is counted with the files.
    pub bytes: u64,
    pub state_bytes: u64,
    pub web_storage_bytes: u64,
    /// Its share of the bundle this device holds (the bundle's size over the instances that
    /// run it), shown with the row only.
    pub bundle_bytes: u64,
    pub created_at_ms: u64,
    /// When this device last opened it; `None` when it never did.
    pub last_opened_at_ms: Option<u64>,
    /// This device hosts it (ADR 0069): the automatic cleanup never touches it.
    pub hosted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageUsageRow {
    pub scope: StorageScope,
    pub name: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageKindUsage {
    pub kind: StorageKind,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageSnapshot {
    pub files: Vec<StorageFile>,
    pub yapps: Vec<StorageYapp>,
    pub by_scope: Vec<StorageUsageRow>,
    pub by_kind: Vec<StorageKindUsage>,
    pub total_bytes: u64,
    /// Some scopes could not be read; the figures are a lower bound.
    pub partial: bool,
}

impl StorageSnapshot {
    #[must_use]
    pub fn from_parts(files: Vec<StorageFile>, mut yapps: Vec<StorageYapp>, partial: bool) -> Self {
        // A message can still name an app after its last local byte is cleared.
        // Only an instance with data contributes a row and a count to either breakdown.
        let mut seen = std::collections::BTreeSet::new();
        yapps.retain(|yapp| yapp.bytes > 0 && seen.insert(yapp.instance));
        let mut by_scope = Vec::new();
        let mut by_kind = Vec::new();
        let mut total_bytes = 0_u64;
        for file in &files {
            total_bytes = total_bytes.saturating_add(file.bytes);
            add_scope(&mut by_scope, file.scope, &file.chat_name, file.bytes);
            add_kind(&mut by_kind, file.kind, file.bytes);
        }
        for yapp in &yapps {
            total_bytes = total_bytes.saturating_add(yapp.bytes);
            add_scope(&mut by_scope, yapp.scope, &yapp.chat_name, yapp.bytes);
            add_kind(&mut by_kind, StorageKind::YappState, yapp.bytes);
        }
        by_scope.sort_by(|left, right| {
            right
                .bytes
                .cmp(&left.bytes)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.scope.cmp(&right.scope))
        });
        by_kind.sort_by_key(|row| row.kind);
        Self {
            files,
            yapps,
            by_scope,
            by_kind,
            total_bytes,
            partial,
        }
    }
}

fn add_scope(rows: &mut Vec<StorageUsageRow>, scope: StorageScope, name: &str, bytes: u64) {
    if let Some(row) = rows.iter_mut().find(|row| row.scope == scope) {
        row.files = row.files.saturating_add(1);
        row.bytes = row.bytes.saturating_add(bytes);
        return;
    }
    rows.push(StorageUsageRow {
        scope,
        name: name.to_owned(),
        files: 1,
        bytes,
    });
}

fn add_kind(rows: &mut Vec<StorageKindUsage>, kind: StorageKind, bytes: u64) {
    if let Some(row) = rows.iter_mut().find(|row| row.kind == kind) {
        row.files = row.files.saturating_add(1);
        row.bytes = row.bytes.saturating_add(bytes);
        return;
    }
    rows.push(StorageKindUsage {
        kind,
        files: 1,
        bytes,
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoragePrune {
    /// Keep files newer than this. `None` keeps every age.
    pub older_than_ms: Option<u64>,
    /// Keep the matching files at or under this many bytes, removing the
    /// oldest first. `None` has no size target.
    pub target_bytes: Option<u64>,
    pub scope: Option<StorageScope>,
    pub kind: Option<StorageKind>,
}

/// The files a prune may remove, oldest first. Last-copy files are left for
/// an explicit confirmation.
#[must_use]
pub fn prune_candidates(snapshot: &StorageSnapshot, filter: StoragePrune) -> Vec<usize> {
    let mut matching: Vec<usize> = snapshot
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| {
            filter.scope.is_none_or(|scope| file.scope == scope)
                && filter.kind.is_none_or(|kind| file.kind == kind)
                && filter
                    .older_than_ms
                    .is_none_or(|oldest| file.last_used_at_ms <= oldest)
                && file.can_delete(false)
        })
        .map(|(index, _)| index)
        .collect();
    matching.sort_by_key(|index| {
        (
            snapshot.files[*index].last_used_at_ms,
            snapshot.files[*index].name.clone(),
        )
    });
    if let Some(target) = filter.target_bytes {
        let mut bytes = matching
            .iter()
            .map(|index| snapshot.files[*index].bytes)
            .sum::<u64>();
        matching.retain(|index| {
            if bytes <= target {
                return false;
            }
            bytes = bytes.saturating_sub(snapshot.files[*index].bytes);
            true
        });
    }
    matching
}

/// Automatic cache eviction order: other people's refetchable content, the
/// least recently used first. Own uploads and last copies never enter it.
#[must_use]
pub fn eviction_order(snapshot: &StorageSnapshot) -> Vec<usize> {
    let mut order: Vec<usize> = snapshot
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| file.counts_for_auto_eviction())
        .map(|(index, _)| index)
        .collect();
    order.sort_by_key(|index| {
        (
            snapshot.files[*index].last_used_at_ms,
            snapshot.files[*index].name.clone(),
        )
    });
    order
}

/// How much a device cache limit would evict, oldest first.
#[must_use]
pub fn evict_to_limit(snapshot: &StorageSnapshot, limit_bytes: u64) -> Vec<usize> {
    let mut bytes = snapshot.total_bytes;
    let mut evicted = Vec::new();
    for index in eviction_order(snapshot) {
        if bytes <= limit_bytes {
            break;
        }
        bytes = bytes.saturating_sub(snapshot.files[index].bytes);
        evicted.push(index);
    }
    evicted
}

/// The Yapp quota this device applies and whether the person must consent to a
/// raise on the next open. The host maximum is absolute; a manifest can only
/// lower it. `granted_bytes` is the effective quota the person agreed to last.
#[must_use]
pub fn yapp_storage_quota(
    declared_bytes: Option<u64>,
    granted_bytes: u64,
    host_max_bytes: u64,
) -> YappQuotaDecision {
    let effective_bytes = declared_bytes.unwrap_or(host_max_bytes).min(host_max_bytes);
    if effective_bytes > granted_bytes {
        YappQuotaDecision::Ask {
            previous_bytes: granted_bytes,
            now_bytes: effective_bytes,
        }
    } else {
        YappQuotaDecision::Open { effective_bytes }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YappQuotaDecision {
    Open { effective_bytes: u64 },
    Ask { previous_bytes: u64, now_bytes: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(byte: u8) -> RoomId {
        RoomId::from_bytes([byte; 32])
    }
    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }
    fn space_file(room_id: RoomId, name: &str, bytes: u64, last_used: u64) -> StorageFile {
        StorageFile {
            target: StorageTarget::Space {
                room_id,
                channel_id: RoomChannelId::from_bytes([3; 32]),
                message_operation_id: RoomOperationId::from_bytes([4; 32]),
                origin_operation_id: RoomOperationId::from_bytes([5; 32]),
                content_id: ContentId::from_bytes([8; 32]),
            },
            kind: StorageKind::Attachments,
            scope: StorageScope::Space { room_id },
            chat_name: "Space".into(),
            name: name.into(),
            media_type: "application/octet-stream".into(),
            bytes,
            last_used_at_ms: last_used,
            own_upload: false,
            last_known_holder: false,
            unshared: false,
            removable: true,
        }
    }
    fn dm_file(peer: AccountId, name: &str, bytes: u64, own: bool) -> StorageFile {
        StorageFile {
            target: StorageTarget::Dm {
                peer_account_id: peer,
                delivery_id: DeliveryId::from_bytes([6; 16]),
                content_id: ContentId::from_bytes([7; 32]),
            },
            kind: StorageKind::Attachments,
            scope: StorageScope::DirectMessage {
                peer_account_id: peer,
            },
            chat_name: "Friend".into(),
            name: name.into(),
            media_type: "application/octet-stream".into(),
            bytes,
            last_used_at_ms: 10,
            own_upload: own,
            last_known_holder: true,
            unshared: false,
            removable: true,
        }
    }

    fn checklist() -> StorageYapp {
        StorageYapp {
            instance: [9; 16],
            name: "Checklist".into(),
            scope: StorageScope::DirectMessage {
                peer_account_id: account(2),
            },
            chat_name: "Friend".into(),
            icon_hash: None,
            context: StorageYappContext::Dm,
            bytes: 10,
            state_bytes: 6,
            web_storage_bytes: 4,
            bundle_bytes: 100,
            created_at_ms: 12,
            last_opened_at_ms: None,
            hosted: false,
        }
    }

    #[test]
    fn storage_counts_each_nonempty_yapp_instance_once_even_with_the_same_name() {
        let first = checklist();
        let second = StorageYapp {
            instance: [8; 16],
            ..checklist()
        };
        let empty = StorageYapp {
            bytes: 0,
            state_bytes: 0,
            web_storage_bytes: 0,
            ..checklist()
        };
        let rows = vec![empty, first.clone(), second.clone(), first.clone()];
        let snapshot = StorageSnapshot::from_parts(vec![], rows, false);
        assert_eq!(snapshot.yapps, vec![first, second]);
        assert_eq!(snapshot.total_bytes, 20);
        assert_eq!(snapshot.by_scope[0].files, 2);
        assert_eq!(snapshot.by_kind[0].files, 2);
        assert_eq!(snapshot.by_kind[0].bytes, 20);
    }

    #[test]
    fn usage_groups_by_scope_and_kind_once() {
        let files = vec![
            space_file(room(1), "one.bin", 100, 10),
            space_file(room(1), "two.bin", 50, 11),
            dm_file(account(2), "three.bin", 25, false),
        ];
        let snapshot = StorageSnapshot::from_parts(files, vec![checklist()], false);
        assert_eq!(snapshot.total_bytes, 185);
        assert_eq!(snapshot.by_scope.len(), 2);
        assert_eq!(snapshot.by_scope[0].bytes, 150);
        assert_eq!(snapshot.by_scope[1].bytes, 35);
        assert_eq!(
            snapshot
                .by_kind
                .iter()
                .find(|row| row.kind == StorageKind::Attachments),
            Some(&StorageKindUsage {
                kind: StorageKind::Attachments,
                files: 3,
                bytes: 175
            })
        );
    }

    #[test]
    fn last_copy_protection_needs_an_explicit_confirmation() {
        let own = dm_file(account(2), "own.bin", 10, true);
        let received = dm_file(account(2), "from-peer.bin", 20, false);
        let copy = space_file(room(1), "copy.bin", 30, 10);
        assert!(!own.can_delete(false));
        assert!(own.can_delete(true));
        assert!(!received.can_delete(false));
        assert!(received.can_delete(true));
        assert!(copy.can_delete(false));
    }

    #[test]
    fn automatic_eviction_is_oldest_first_and_never_last_copies() {
        let files = vec![
            space_file(room(1), "new.bin", 100, 30),
            space_file(room(1), "old.bin", 50, 10),
            space_file(room(1), "middle.bin", 75, 20),
            dm_file(account(2), "received.bin", 20, false),
        ];
        let snapshot = StorageSnapshot::from_parts(files, Vec::new(), false);
        assert_eq!(eviction_order(&snapshot), vec![1, 2, 0]);
        assert_eq!(evict_to_limit(&snapshot, 120), vec![1, 2]);
    }

    #[test]
    fn prune_filters_by_age_scope_kind_and_size_oldest_first() {
        let files = vec![
            space_file(room(1), "old-large.bin", 100, 10),
            space_file(room(1), "old-small.bin", 50, 20),
            space_file(room(2), "other-space.bin", 40, 30),
            dm_file(account(2), "dm.bin", 30, false),
            space_file(room(1), "new.bin", 10, 100),
        ];
        let snapshot = StorageSnapshot::from_parts(files, Vec::new(), false);
        let filter = StoragePrune {
            older_than_ms: Some(50),
            target_bytes: Some(120),
            scope: Some(StorageScope::Space { room_id: room(1) }),
            kind: Some(StorageKind::Attachments),
        };
        assert_eq!(prune_candidates(&snapshot, filter), vec![0]);
        let all = StoragePrune::default();
        assert_eq!(prune_candidates(&snapshot, all), vec![0, 1, 2, 4]);
    }

    #[test]
    fn a_raised_yapp_quota_asks_and_the_host_maximum_wins() {
        assert_eq!(
            yapp_storage_quota(Some(64), 32, 100),
            YappQuotaDecision::Ask {
                previous_bytes: 32,
                now_bytes: 64
            }
        );
        assert_eq!(
            yapp_storage_quota(Some(64), 64, 100),
            YappQuotaDecision::Open {
                effective_bytes: 64
            }
        );
        assert_eq!(
            yapp_storage_quota(Some(1_000), 0, 100),
            YappQuotaDecision::Ask {
                previous_bytes: 0,
                now_bytes: 100
            }
        );
    }
}

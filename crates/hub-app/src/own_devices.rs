//! Test round 2026-10-15 #34: this account's other devices as its own devices see them -- name,
//! platform and when each last ran -- and which of them look unused.
//!
//! - **Evidence.** Each device declares itself in the account core (`DEVICE_FEATURES`, with its
//!   [`DeviceLabel`]) at runtime start and again when its newest declaration is a day old
//!   (`account_checkpoint`). The declaration's signed `created_at_ms` is when that device last
//!   ran; account sync and the encrypted backup carry it to every device of the account and to
//!   nobody else (account-core operations go only to the account's own devices). A live account
//!   sync with a sibling (RAM, `device_connection_observations`) counts too, but every live
//!   observation is process-local and lost on restart: after a launch only the signed
//!   declarations remain until the next live sync. A time ahead of this clock counts as at most
//!   [`ALLOWED_CLOCK_SKEW_MS`] ahead.
//! - **Restore time.** A device restored from the recovery words keeps the backup search
//!   window's `opened_ms` in the store as its restore time (`restored_at_ms`). The window opens
//!   once for that restore; opening, skipping, backgrounding or closing it never resets
//!   `opened_ms`, and a later launch leaves the existing window as it is.
//! - **Unused** ([`UNUSED_AFTER_MS`]): not seen for 14 days. The Home strip reads it.
//! - **Unseen since restore**: on a device restored from the recovery words, an active device
//!   not seen since that restore. Only the restore step's device review reads it, never the Home
//!   strip; a device unseen for less than [`UNUSED_AFTER_MS`] is not unused just because it was
//!   not seen since the restore.
//! - **Inactive** ([`INACTIVE_AFTER_MS`]): not seen for 30 days. Computed, never stored and
//!   never a governance change: this device stops retrying account sync with it and stops
//!   dialing it directly; its first verified contact makes it active again and the normal sync
//!   catches it up. Unknown evidence is never unused or inactive.
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

use hub_core::{
    bounded::BoundedString,
    domain::{DEVICE_LABEL_NAME_BYTES, DEVICE_LABEL_PLATFORM_BYTES, DeviceLabel},
    ids::{AccountId, DeviceId, OperationId},
    limits::ALLOWED_CLOCK_SKEW_MS,
};
use hub_crypto::DeviceKeyBundle;
use hub_viewbase::DeviceFeatureProjection;

/// The newest record (by source sequence) of each device the manifest lists as active, `skip`
/// excluded. A device-keyed record of a revoked or replaced device -- a wake interest, a ring
/// hold -- decides nothing, even while the account core still holds it.
pub(crate) fn latest_per_active_device<'a, T>(
    records: impl IntoIterator<Item = ((DeviceId, u32), u64, &'a T)>,
    active: &[hub_core::manifest::ActiveDeviceEntry],
    skip: Option<(DeviceId, u32)>,
) -> BTreeMap<(DeviceId, u32), (u64, &'a T)> {
    let mut latest = BTreeMap::<(DeviceId, u32), (u64, &'a T)>::new();
    for (key, source_seq, record) in records {
        if Some(key) == skip
            || !active
                .iter()
                .any(|device| (device.device_id, device.device_generation) == key)
        {
            continue;
        }
        if latest.get(&key).is_none_or(|(seq, _)| *seq < source_seq) {
            latest.insert(key, (source_seq, record));
        }
    }
    latest
}

use crate::{DeviceAuthorityStatus, DeviceManagementError, HubApp};

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// A device not seen for this long is flagged as unused.
pub const UNUSED_AFTER_MS: u64 = 14 * DAY_MS;
/// A device not seen for this long is inactive: no account sync retries, no direct dials.
pub const INACTIVE_AFTER_MS: u64 = 30 * DAY_MS;
/// A device declares itself again once its newest declaration is this old.
pub(crate) const DECLARATION_REFRESH_MS: u64 = DAY_MS;

/// This process's local device label and whether a person chose it (a rename) rather than the
/// machine's host name being filled in at startup.
#[derive(Default)]
struct LocalLabel {
    value: Option<DeviceLabel>,
    edited: bool,
}

/// The newest declaration of each device of the local account, as the last prepared account
/// view held it, and this device's own label.
#[derive(Default)]
pub(crate) struct OwnDevicesState {
    label: Mutex<LocalLabel>,
    #[expect(
        clippy::type_complexity,
        reason = "One account-owned declaration book indexes exact device generations."
    )]
    declarations: Mutex<(Option<AccountId>, BTreeMap<(DeviceId, u32), Declared>)>,
    /// When this process last checked its own declaration, so maintenance checks once a day.
    pub(crate) declaration_checked_at: Mutex<Option<u64>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Declared {
    created_at_ms: u64,
    label: Option<DeviceLabel>,
}

/// Accounts with committed device-declaration changes whose cache refresh is still due. Each
/// commit advances the account's revision; a successful refresh clears only the revision it read.
#[derive(Default)]
pub(crate) struct OwnDevicesRefreshState {
    pending: Mutex<BTreeMap<AccountId, u64>>,
}

impl OwnDevicesRefreshState {
    pub(crate) fn note_changed(&self, account: AccountId) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let next = pending
            .get(&account)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        pending.insert(account, if next == 0 { 1 } else { next });
    }

    fn pending_version(&self, account: AccountId) -> Option<u64> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account)
            .copied()
    }

    fn clear_if_unchanged(&self, account: AccountId, covered: u64) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.get(&account) == Some(&covered) {
            pending.remove(&account);
        }
    }
}

/// One other device of the account, for the restore step and the Devices page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnDeviceReview {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub status: DeviceAuthorityStatus,
    pub name: Option<String>,
    pub platform: Option<String>,
    pub last_seen_ms: Option<u64>,
    /// Not seen for [`UNUSED_AFTER_MS`].
    pub unused: bool,
    /// On a restored device, not seen since that restore: the restore step's review uses it.
    pub unseen_since_restore: bool,
    /// Not seen for [`INACTIVE_AFTER_MS`].
    pub inactive: bool,
}

fn bounded<const N: usize>(text: &str) -> Option<BoundedString<N>> {
    let mut end = text.len().min(N);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let trimmed = text[..end].trim();
    (!trimmed.is_empty())
        .then(|| BoundedString::new(trimmed.to_owned()).ok())
        .flatten()
}

impl OwnDevicesState {
    /// Remembers the declarations `features` names for `account`.
    pub(crate) fn observe(
        &self,
        account: AccountId,
        features: &BTreeMap<(DeviceId, u32), DeviceFeatureProjection>,
    ) {
        let mut declarations = self
            .declarations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        declarations.0 = Some(account);
        declarations.1 = features
            .iter()
            .map(|(key, projection)| {
                (
                    *key,
                    Declared {
                        created_at_ms: projection.created_at_ms,
                        label: projection.label.clone(),
                    },
                )
            })
            .collect();
    }

    fn declared(&self, account: AccountId, device: (DeviceId, u32)) -> Option<Declared> {
        let declarations = self
            .declarations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (declarations.0 == Some(account))
            .then(|| declarations.1.get(&device).cloned())
            .flatten()
    }
}

/// The later of the signed declaration time (capped at the skew past `now_ms`) and a live
/// observation.
fn last_seen(declared: Option<u64>, observed: Option<u64>, now_ms: u64) -> Option<u64> {
    let signed = declared.map(|at| at.min(now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)));
    signed.max(observed)
}

/// Whether the review offers a device with `status` for removal: only what governance still
/// lets act. A revoked, inactive or conflicting generation is already out of the account.
fn removable(status: DeviceAuthorityStatus) -> bool {
    matches!(
        status,
        DeviceAuthorityStatus::Active | DeviceAuthorityStatus::Pending
    )
}

fn unseen_for(last_seen: Option<u64>, now_ms: u64, limit: u64) -> bool {
    last_seen.is_some_and(|seen| now_ms.saturating_sub(seen) >= limit)
}

/// Whether an active device was not seen since this device's restore. The restore step's
/// signal only: the Home strip uses [`unseen_for`] with [`UNUSED_AFTER_MS`].
fn unseen_since_restore(seen: Option<u64>, restored_at_ms: Option<u64>) -> bool {
    restored_at_ms.is_some_and(|restored| seen.is_none_or(|seen| seen < restored))
}

impl HubApp {
    fn write_local_device_label(&self, name: &str, platform: &str, edited: bool) {
        let platform = bounded::<DEVICE_LABEL_PLATFORM_BYTES>(platform);
        let name = if name.trim().is_empty() && !edited {
            platform.as_ref().map_or("", |value| value.as_str())
        } else {
            name
        };
        let value = bounded::<DEVICE_LABEL_NAME_BYTES>(name)
            .zip(platform)
            .map(|(name, platform)| DeviceLabel { name, platform });
        *self
            .own_devices
            .label
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = LocalLabel { value, edited };
    }

    /// This device's name and platform, which its declarations carry to its siblings. Bounded to
    /// the label's limits; blank parts leave the label out.
    pub fn set_local_device_label(&self, name: &str, platform: &str) {
        self.write_local_device_label(name, platform, true);
    }

    /// The machine's default label at startup: it does not mark the person as having renamed this
    /// device, so a declaration already carrying a chosen name is kept.
    pub fn init_local_device_label(&self, name: &str, platform: &str) {
        self.write_local_device_label(name, platform, false);
    }

    pub(crate) fn local_device_label(&self) -> Option<DeviceLabel> {
        self.own_devices
            .label
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .value
            .clone()
    }

    /// The name this device currently shows for itself: the chosen label or the default.
    pub fn local_device_label_name(&self) -> Option<String> {
        self.local_device_label()
            .map(|label| label.name.as_str().to_owned())
    }

    pub(crate) fn local_device_label_edited(&self) -> bool {
        self.own_devices
            .label
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .edited
    }

    /// Keeps the label a signed declaration already carries when this process has not renamed
    /// the device; a device restarted with a chosen name keeps it.
    pub(crate) fn adopt_declared_local_device_label(&self, label: Option<DeviceLabel>) {
        let mut current = self
            .own_devices
            .label
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !current.edited {
            current.value = label;
        }
    }

    /// Renames this device and publishes the declaration at once so the account's other devices
    /// learn the new label. A failure leaves the previous local label in place.
    pub fn rename_local_device(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        platform: &str,
        now_ms: u64,
    ) -> Result<Option<OperationId>, crate::AccountCheckpointError> {
        self.redeclare_local_device_label(device, name, platform, now_ms, true)
    }

    /// Resets this device's label to the machine's default name and publishes it, so automatic
    /// names follow the OS again. A failure leaves the previous local label in place.
    pub fn reset_local_device_label(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        platform: &str,
        now_ms: u64,
    ) -> Result<Option<OperationId>, crate::AccountCheckpointError> {
        self.redeclare_local_device_label(device, name, platform, now_ms, false)
    }

    fn redeclare_local_device_label(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        platform: &str,
        now_ms: u64,
        edited: bool,
    ) -> Result<Option<OperationId>, crate::AccountCheckpointError> {
        let previous = self
            .own_devices
            .label
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let previous_value = previous.value.clone();
        let previous_edited = previous.edited;
        drop(previous);
        self.write_local_device_label(name, platform, edited);
        // A reset with no resolvable default still clears the signed label instead of letting
        // declaration publication fall back to the name it is clearing.
        if !edited && self.local_device_label().is_none() {
            self.own_devices
                .label
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .edited = true;
        }
        match self.account_checkpoints().declare_device(device, now_ms) {
            Ok(operation) => {
                if operation.is_some()
                    && let Ok(Some(identity)) = self.store().local_identity()
                {
                    self.notify_account_state_changed(identity.account_id());
                }
                Ok(operation)
            }
            Err(error) => {
                *self
                    .own_devices
                    .label
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = LocalLabel {
                    value: previous_value,
                    edited: previous_edited,
                };
                Err(error)
            }
        }
    }

    pub(crate) fn observe_own_device_declarations(
        &self,
        account: AccountId,
        features: &BTreeMap<(DeviceId, u32), DeviceFeatureProjection>,
    ) {
        self.own_devices.observe(account, features);
    }

    pub(crate) fn own_devices_refresh_needed(&self, account: AccountId) -> bool {
        self.own_devices_refresh.pending_version(account).is_some()
    }

    /// Refresh the local label cache from signed declarations after account sync brings in a
    /// sibling's declaration (and before the Devices page re-reads the device list).
    pub(crate) fn refresh_own_devices(&self, account: AccountId) {
        let covered = self.own_devices_refresh.pending_version(account);
        let refreshed = crate::run_store_work(|| {
            let Ok(prepared) = self.prepare_rebuilt_account_view(account) else {
                return false;
            };
            self.observe_own_device_declarations(account, prepared.base.device_features());
            self.publish_state_invalidation(
                account,
                [crate::StateInvalidationScope::AccountProjection],
            )
            .is_ok()
        });
        if refreshed && let Some(covered) = covered {
            self.own_devices_refresh
                .clear_if_unchanged(account, covered);
        }
    }

    fn own_device_last_seen(
        &self,
        identity: hub_store::LocalIdentity,
        device: (DeviceId, u32),
        now_ms: u64,
    ) -> Option<u64> {
        let declared = self
            .own_devices
            .declared(identity.account_id(), device)
            .map(|declared| declared.created_at_ms);
        let observed = self.last_successful_device_contact_at(
            identity.account_id(),
            identity.device_id(),
            identity.device_generation(),
            device.0,
            device.1,
        );
        last_seen(declared, observed, now_ms)
    }

    /// Whether `device`, another device of the local account, is inactive (see the module doc).
    /// Unknown evidence, another account or this device itself is never inactive.
    pub(crate) fn own_device_inactive(
        &self,
        account: AccountId,
        device: (DeviceId, u32),
        now_ms: u64,
    ) -> bool {
        let Ok(Some(identity)) = self.store().local_identity() else {
            return false;
        };
        if identity.account_id() != account
            || device == (identity.device_id(), identity.device_generation())
        {
            return false;
        }
        unseen_for(
            self.own_device_last_seen(identity, device, now_ms),
            now_ms,
            INACTIVE_AFTER_MS,
        )
    }

    /// Whether `device` currently carries a warning derived from its last-seen evidence, so a
    /// verified contact that clears one refreshes the account projection.
    pub(crate) fn own_device_warned(&self, device: (DeviceId, u32), now_ms: u64) -> bool {
        self.own_device_seen(device, DeviceAuthorityStatus::Active, now_ms)
            .is_some_and(|seen| seen.unused || seen.unseen_since_restore || seen.inactive)
    }

    /// What the account's records and this device's observations say of `device`, another
    /// device of the local account with authority `status`, from the declarations the last
    /// prepared account view held (no rebuild).
    pub fn own_device_seen(
        &self,
        device: (DeviceId, u32),
        status: DeviceAuthorityStatus,
        now_ms: u64,
    ) -> Option<OwnDeviceReview> {
        let identity = self.store().local_identity().ok()??;
        let restored_at = (identity.kind() == hub_store::LocalIdentityKind::Restored)
            .then(|| crate::account_restore::backup_search::restored_at_ms(self))
            .flatten();
        let label = self
            .own_devices
            .declared(identity.account_id(), device)
            .and_then(|declared| declared.label);
        let seen = self.own_device_last_seen(identity, device, now_ms);
        let active = status == DeviceAuthorityStatus::Active;
        let before_restore = unseen_since_restore(seen, restored_at);
        Some(OwnDeviceReview {
            device_id: device.0,
            device_generation: device.1,
            status,
            name: label.as_ref().map(|label| label.name.as_str().to_owned()),
            platform: label.map(|label| label.platform.as_str().to_owned()),
            last_seen_ms: seen,
            unused: active && unseen_for(seen, now_ms, UNUSED_AFTER_MS),
            unseen_since_restore: active && before_restore,
            inactive: active && unseen_for(seen, now_ms, INACTIVE_AFTER_MS),
        })
    }

    /// The account's other devices that can still be removed (active or pending in the signed
    /// governance) with their names, platforms and last-seen times, from a freshly prepared
    /// account view: the restore step's list. A removed device stays out even when older
    /// account records (a backup's declarations, a sibling's sync) still name it (#65).
    pub fn own_device_review(
        &self,
        now_ms: u64,
    ) -> Result<Vec<OwnDeviceReview>, DeviceManagementError> {
        let devices = self.devices().list_readonly()?;
        if let Ok(prepared) = self.prepare_rebuilt_account_view(devices.account_id) {
            self.observe_own_device_declarations(
                devices.account_id,
                prepared.base.device_features(),
            );
        }
        let account = devices.account_id;
        let removed_but_named = devices
            .devices
            .iter()
            .filter(|device| !device.is_local && !removable(device.status))
            .filter(|device| {
                let key = (device.device_id, device.device_generation);
                self.own_devices.declared(account, key).is_some()
            })
            .count();
        if removed_but_named > 0 {
            tracing::info!(
                devices = removed_but_named,
                "own devices: removed devices still named by account records stay out"
            );
        }
        Ok(devices
            .devices
            .into_iter()
            .filter(|device| !device.is_local && removable(device.status))
            .filter_map(|device| {
                self.own_device_seen(
                    (device.device_id, device.device_generation),
                    device.status,
                    now_ms,
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(device: u8) -> hub_core::manifest::ActiveDeviceEntry {
        hub_core::manifest::ActiveDeviceEntry {
            device_id: DeviceId::from_bytes([device; 32]),
            device_generation: 1,
            signing_public_key: hub_core::wire::Ed25519PublicKey::from_bytes([device; 32]),
            encryption_public_key: hub_core::wire::X25519PublicKey::from_bytes([device; 32]),
            iroh_endpoint_id: hub_core::ids::IrohEndpointId::from_bytes([device; 32]),
        }
    }

    /// H22: a revoked device's newest wake interest or ring hold -- still held by the account
    /// core until its writer retires -- decides nothing; only devices the manifest lists count.
    #[test]
    fn a_revoked_devices_device_records_decide_nothing() {
        let key = |device: u8| (DeviceId::from_bytes([device; 32]), 1);
        let records = [
            (key(1), 1, &"old"),
            (key(1), 3, &"new"),
            (key(2), 9, &"revoked"),
            (key(3), 1, &"own"),
        ];
        let latest = latest_per_active_device(records, &[entry(1), entry(3)], Some(key(3)));
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[&key(1)], (3, &"new"));
        assert!(
            !latest.contains_key(&key(2)),
            "a revoked device's record decides nothing"
        );
    }

    #[test]
    fn last_seen_caps_a_future_declaration_and_takes_the_later_evidence() {
        let now = 100 * DAY_MS;
        assert_eq!(last_seen(None, None, now), None);
        assert_eq!(
            last_seen(Some(now + DAY_MS), None, now),
            Some(now + ALLOWED_CLOCK_SKEW_MS)
        );
        assert_eq!(last_seen(Some(5), Some(9), now), Some(9));
        assert!(
            !unseen_for(None, now, INACTIVE_AFTER_MS),
            "unknown is never inactive"
        );
        assert!(
            !unseen_for(None, now, UNUSED_AFTER_MS),
            "unknown is never unused"
        );
        assert!(unseen_for(Some(now - 30 * DAY_MS), now, INACTIVE_AFTER_MS));
        assert!(!unseen_for(Some(now - 29 * DAY_MS), now, INACTIVE_AFTER_MS));
    }

    /// #84: on a restored device, a sibling seen 10 minutes ago (or never seen) is not unused;
    /// only fourteen silent days make it unused. The restore step keeps its own signal for a
    /// sibling not seen since the restore.
    #[test]
    fn a_restored_device_is_unused_only_after_fourteen_silent_days() {
        let restored = 100 * DAY_MS;
        let ten_minutes = 10 * 60 * 1_000;
        let now = restored + ten_minutes;
        let recent = Some(now);
        assert!(!unseen_for(recent, now, UNUSED_AFTER_MS));
        assert!(!unseen_since_restore(recent, Some(restored)));
        assert!(!unseen_for(None, now, UNUSED_AFTER_MS));
        assert!(unseen_since_restore(None, Some(restored)));
        let now = restored + 15 * DAY_MS;
        assert!(unseen_for(Some(now - 15 * DAY_MS), now, UNUSED_AFTER_MS));
        assert!(unseen_since_restore(Some(restored - 1), Some(restored)));
        assert!(!unseen_since_restore(Some(restored), Some(restored)));
    }

    #[test]
    fn only_active_or_pending_devices_are_offered_for_removal() {
        assert!(removable(DeviceAuthorityStatus::Active));
        assert!(removable(DeviceAuthorityStatus::Pending));
        assert!(!removable(DeviceAuthorityStatus::Revoked));
        assert!(!removable(DeviceAuthorityStatus::Inactive));
        assert!(!removable(DeviceAuthorityStatus::Conflict));
    }

    #[test]
    fn a_label_is_trimmed_to_its_bounds_on_a_char_boundary() {
        let long = "é".repeat(40);
        let name = bounded::<DEVICE_LABEL_NAME_BYTES>(&long).unwrap();
        assert!(name.as_str().len() <= DEVICE_LABEL_NAME_BYTES);
        assert!(bounded::<DEVICE_LABEL_PLATFORM_BYTES>("   ").is_none());
    }
}

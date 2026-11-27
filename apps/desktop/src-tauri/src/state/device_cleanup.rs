//! ADR 0062: the cleanup a device removal offers -- every message the removed device wrote in
//! the last hour, day or week, deleted for everyone in Spaces, groups and DMs through the
//! ordinary deletes, one per message.
//!
//! L5: a cleanup is a durable intent (`device-cleanup.json`) written before its first delete
//! and removed after its last. A quit or crash in between leaves it, and the next start runs it
//! again over the same window: the messages since the time the owner asked, never a window
//! moved on by the restart. What was deleted already is no longer listed, so nothing is deleted
//! twice.
//!
//! E3/T6: a cleanup only runs for a device the account list shows as revoked or whose removal
//! this machine is running, never for the local device. An intent that fails that check, or names
//! an unreadable id, can never run and is dropped.

use std::sync::atomic::Ordering;

use hub_app::ScopedDeviceMessage;
use hub_core::ids::{AccountId, DeliveryId};
use serde::{Deserialize, Serialize};

use super::{
    DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms,
    scoped_spaces::{map_scoped_room_error, scoped_stale_binding},
    settings_file::{read_sealed_settings_file, write_sealed_settings_file},
};

/// The cleanups asked for and not finished yet.
const INTENT_FILE: &str = "device-cleanup.json";

/// How long a cleanup that could not resume (the account not ready, the app locked) waits
/// before it tries again.
const RESUME_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// One cleanup asked for: the removed device and the start of its window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CleanupIntent {
    device_id: String,
    device_generation: u32,
    since_ms: u64,
}

/// One cleanup runs at a time, so two never interleave their intent file writes.
static CLEANUP_RUN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The windows the removal dialog offers: one hour, one day and one week.
const CLEANUP_WINDOWS_MS: [u64; 3] = [3_600_000, 86_400_000, 604_800_000];

/// How many deletes go out before the cleanup pauses, and for how long.
const CLEANUP_BATCH: usize = 25;
const CLEANUP_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);

type DeviceMessages = (Vec<ScopedDeviceMessage>, Vec<(AccountId, DeliveryId)>);

impl DesktopState {
    /// E3: a cleanup only touches a device the account list shows as revoked, or one whose
    /// removal this machine is running. The local device is never a target, whatever its status.
    fn require_removed_device(
        &self,
        device_id: &str,
        device_generation: u32,
    ) -> Result<(), DesktopStateError> {
        let parsed = super::device::parse_device_id(device_id)?;
        let devices = self
            .app
            .devices()
            .list_readonly()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let Some(device) = devices.devices.iter().find(|device| {
            device.device_id == parsed && device.device_generation == device_generation
        }) else {
            return Err(DesktopStateError::DeviceCleanupNotRemoved);
        };
        if device.is_local {
            return Err(DesktopStateError::CannotRevokeLocalDevice);
        }
        let removing = matches!(
            self.device_book.removal(device_id, device_generation),
            Some(super::DeviceRemoval::Removing | super::DeviceRemoval::Publishing)
        );
        if device.status != hub_app::DeviceAuthorityStatus::Revoked && !removing {
            return Err(DesktopStateError::DeviceCleanupNotRemoved);
        }
        Ok(())
    }

    /// How many messages the device `device_id` at `device_generation` wrote in the last
    /// `window_ms` that this device shows: what the removal's cleanup deletes.
    pub async fn count_device_messages(
        &self,
        device_id: String,
        device_generation: u32,
        window_ms: u64,
    ) -> Result<u32, DesktopStateError> {
        let since_ms = window_start(window_ms)?;
        let (spaces, dms) = self
            .device_messages(&device_id, device_generation, since_ms)
            .await?;
        Ok(u32::try_from(spaces.len() + dms.len()).unwrap_or(u32::MAX))
    }

    /// Deletes for everyone every message the device `device_id` at `device_generation` wrote
    /// in the last `window_ms` that this device shows, each through its ordinary delete; one
    /// that fails is logged and skipped. Returns how many were deleted. The intent is durable
    /// first (see the module doc).
    pub async fn delete_device_messages(
        &self,
        device_id: String,
        device_generation: u32,
        window_ms: u64,
    ) -> Result<u32, DesktopStateError> {
        // E3: never delete for a device that is not revoked or being removed here.
        self.require_removed_device(&device_id, device_generation)?;
        let intent = CleanupIntent {
            device_id,
            device_generation,
            since_ms: window_start(window_ms)?,
        };
        let _run = CLEANUP_RUN.lock().await;
        let mut intents = self.cleanup_intents();
        intents.retain(|kept| {
            (kept.device_id.as_str(), kept.device_generation)
                != (intent.device_id.as_str(), intent.device_generation)
        });
        intents.push(intent.clone());
        self.write_cleanup_intents(&intents)?;
        let deleted = self.run_cleanup(&intent).await?;
        self.finish_cleanup(&intent)?;
        Ok(deleted)
    }

    /// L5: runs again every cleanup a quit or crash left unfinished, over its own window. One
    /// that cannot run yet (no ready account, a locked app) is tried again after
    /// [`RESUME_RETRY`]; this returns once none is left, or once shutdown began, so it
    /// keeps no closed account's state alive.
    pub async fn resume_device_cleanups(&self) {
        loop {
            if self.shutting_down.load(Ordering::Acquire) {
                return;
            }
            let resumed = {
                let _run = CLEANUP_RUN.lock().await;
                let mut resumed = Ok(());
                for intent in self.cleanup_intents() {
                    match self.run_cleanup(&intent).await {
                        Ok(deleted) => {
                            tracing::info!(deleted, "device cleanup: resumed and finished");
                            if let Err(error) = self.finish_cleanup(&intent) {
                                resumed = Err(error);
                            }
                        }
                        // A device id no build writes can never run: it is dropped. So is a
                        // device the list does not show as revoked or in removal (E3/T6).
                        Err(DesktopStateError::InvalidDeviceId)
                        | Err(DesktopStateError::DeviceCleanupNotRemoved)
                        | Err(DesktopStateError::CannotRevokeLocalDevice) => {
                            tracing::warn!(
                                "device cleanup: an intent that can never run was dropped"
                            );
                            if let Err(error) = self.finish_cleanup(&intent) {
                                resumed = Err(error);
                            }
                        }
                        Err(error) => resumed = Err(error),
                    }
                }
                resumed
            };
            match resumed {
                Ok(()) => return,
                Err(error) => {
                    tracing::debug!(?error, "device cleanup: resuming waits");
                    if self
                        .until_shutdown(tokio::time::sleep(RESUME_RETRY))
                        .await
                        .is_none()
                    {
                        return;
                    }
                }
            }
        }
    }

    fn cleanup_intents(&self) -> Vec<CleanupIntent> {
        read_sealed_settings_file(&self.app.store().data_dir().join(INTENT_FILE))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "device cleanup: the unfinished cleanups could not be read");
                None
            })
            .unwrap_or_default()
    }

    fn write_cleanup_intents(&self, intents: &[CleanupIntent]) -> Result<(), DesktopStateError> {
        let path = self.app.store().data_dir().join(INTENT_FILE);
        let written = if intents.is_empty() {
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                result => result,
            }
        } else {
            write_sealed_settings_file(&path, &intents)
        };
        written.map_err(|error| {
            tracing::warn!(%error, "device cleanup: the cleanup intent could not be written");
            DesktopStateError::StateUnavailable
        })
    }

    fn finish_cleanup(&self, intent: &CleanupIntent) -> Result<(), DesktopStateError> {
        let mut intents = self.cleanup_intents();
        intents.retain(|kept| kept != intent);
        self.write_cleanup_intents(&intents)
    }

    async fn run_cleanup(&self, intent: &CleanupIntent) -> Result<u32, DesktopStateError> {
        // T6: a resumed intent is re-checked, so one whose device is no longer revoked (or whose
        // removal never happened) is dropped by the resume loop.
        self.require_removed_device(&intent.device_id, intent.device_generation)?;
        let (spaces, dms) = self
            .device_messages(&intent.device_id, intent.device_generation, intent.since_ms)
            .await?;
        let mut deleted = 0_usize;
        if !spaces.is_empty() {
            let device = self
                .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
                .await?;
            // F4: paced batches, so a week of messages never floods the device or the network.
            for batch in spaces.chunks(CLEANUP_BATCH) {
                let now = now_ms()?;
                deleted += hub_app::run_store_work(|| {
                    self.app.scoped_rooms().delete_device_messages(
                        device.signing_device(),
                        batch,
                        now,
                    )
                });
                tokio::time::sleep(CLEANUP_PAUSE).await;
            }
        }
        for (index, (peer, delivery)) in dms.into_iter().enumerate() {
            if index > 0 && index % CLEANUP_BATCH == 0 {
                tokio::time::sleep(CLEANUP_PAUSE).await;
            }
            match self
                .delete_direct_message(encode_id(peer.as_bytes()), encode_id(delivery.as_bytes()))
                .await
            {
                Ok(_) => deleted += 1,
                Err(error) => tracing::warn!(
                    ?error,
                    "device cleanup: deleting a removed device's DM failed"
                ),
            }
        }
        Ok(u32::try_from(deleted).unwrap_or(u32::MAX))
    }

    async fn device_messages(
        &self,
        device_id: &str,
        device_generation: u32,
        since_ms: u64,
    ) -> Result<DeviceMessages, DesktopStateError> {
        let device_id = super::device::parse_device_id(device_id)?;
        let local_account = {
            let _operation = self.operations.write().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            identity.account_id()
        };
        let spaces = hub_app::run_store_work(|| {
            self.app
                .scoped_rooms()
                .device_messages_since(device_id, device_generation, since_ms)
        })
        .map_err(map_scoped_room_error)?;
        let dms = self
            .app
            .message_history()
            .device_messages_since(local_account, device_id, device_generation, since_ms)
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        Ok((spaces, dms))
    }
}

/// The start of the last `window_ms`, one of the windows the dialog offers.
fn window_start(window_ms: u64) -> Result<u64, DesktopStateError> {
    if !CLEANUP_WINDOWS_MS.contains(&window_ms) {
        return Err(DesktopStateError::InvalidSendRequest);
    }
    Ok(now_ms()?.saturating_sub(window_ms))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::Path;

    /// L5: an account with a sibling device the list shows as revoked, so a cleanup intent for it
    /// passes the removal check and can actually resume. Answers its id and generation.
    async fn revoked_device_fixture(directory: &Path) -> (String, u32) {
        use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
        use hub_viewbase::{ManifestCatalog, validate_complete_governance};

        let state = DesktopState::open(Some(directory)).unwrap();
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let account_id = identity.account_id();
        let current = state
            .app
            .store()
            .governance()
            .load_page(account_id, None, 512)
            .unwrap();
        let root = state.app.unlock_local_root_windows().unwrap();
        let sibling = hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        let authorized = root
            .root()
            .authorize_device(
                &sibling,
                IrohEndpointId::from_bytes([0xad; 32]),
                GovernanceRefs::new(current.frontier.clone()).unwrap(),
                1,
            )
            .unwrap();
        let revoked = root
            .root()
            .revoke_device(
                sibling.device_id(),
                sibling.generation(),
                0,
                None,
                GovernanceRefs::new(vec![authorized.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        root.lock();
        let mut operations = current.operations;
        operations.push(authorized);
        operations.push(revoked);
        let complete = validate_complete_governance(account_id, &operations).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        state
            .app
            .store()
            .merge_governance_with_manifest(
                &operations,
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
            )
            .unwrap();
        (
            encode_id(sibling.device_id().as_bytes()),
            sibling.generation(),
        )
    }

    /// T6: a durable intent whose device the list no longer shows as removed is dropped by the
    /// resume loop, so it can never run again.
    #[tokio::test]
    async fn an_intent_for_a_device_not_being_removed_is_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let intent = CleanupIntent {
            device_id: "11".repeat(32),
            device_generation: 1,
            since_ms: 1_790_000_000_000,
        };
        // The quit came after the intent was written and before the cleanup finished.
        state
            .write_cleanup_intents(std::slice::from_ref(&intent))
            .unwrap();
        drop(state);
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(state.cleanup_intents(), vec![intent]);
        state.resume_device_cleanups().await;
        assert!(state.cleanup_intents().is_empty());
        assert!(!directory.path().join(INTENT_FILE).exists());
    }

    /// E3: a device the account list does not show as revoked or being removed is refused, and
    /// no durable intent is left for it. The local device is refused too, never cleaned.
    #[tokio::test]
    async fn a_cleanup_for_a_live_device_is_refused_without_an_intent() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        assert!(matches!(
            state
                .delete_device_messages("22".repeat(32), 1, CLEANUP_WINDOWS_MS[0])
                .await,
            Err(DesktopStateError::DeviceCleanupNotRemoved)
        ));
        let identity = state.app.store().local_identity().unwrap().unwrap();
        assert!(matches!(
            state
                .delete_device_messages(
                    encode_id(identity.device_id().as_bytes()),
                    identity.device_generation(),
                    CLEANUP_WINDOWS_MS[0],
                )
                .await,
            Err(DesktopStateError::CannotRevokeLocalDevice)
        ));
        assert!(state.cleanup_intents().is_empty());
        assert!(!directory.path().join(INTENT_FILE).exists());
    }

    /// F5: a resume waiting to try again ends once shutdown begins, and keeps its intent for
    /// the next start; before, it slept and retried for as long as the process lived.
    #[tokio::test]
    async fn a_waiting_resume_ends_when_shutdown_begins() {
        let directory = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        // No account yet: the intent cannot run, so the resume waits to try again.
        let intent = CleanupIntent {
            device_id: "33".repeat(32),
            device_generation: 1,
            since_ms: 1_790_000_000_000,
        };
        state
            .write_cleanup_intents(std::slice::from_ref(&intent))
            .unwrap();
        let resume = tokio::spawn({
            let state = std::sync::Arc::clone(&state);
            async move { state.resume_device_cleanups().await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!resume.is_finished(), "the resume waits to try again");
        let _ = state.shutdown_network().await;
        tokio::time::timeout(std::time::Duration::from_secs(5), resume)
            .await
            .expect("the resume ends once shutdown began")
            .unwrap();
        assert_eq!(state.cleanup_intents(), vec![intent]);
    }

    /// An intent no build writes is dropped instead of retried forever.
    #[tokio::test]
    async fn an_unreadable_intent_is_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .write_cleanup_intents(&[CleanupIntent {
                device_id: "not a device".to_owned(),
                device_generation: 1,
                since_ms: 0,
            }])
            .unwrap();
        state.resume_device_cleanups().await;
        assert!(state.cleanup_intents().is_empty());
    }

    /// L5: a cleanup a quit interrupted is still on disk at the next start over the same window,
    /// and the resume finishes it for the revoked device and removes the intent.
    #[tokio::test]
    async fn an_interrupted_cleanup_resumes_over_the_same_window() {
        let directory = tempfile::tempdir().unwrap();
        let (device_id, device_generation) = revoked_device_fixture(directory.path()).await;
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let intent = CleanupIntent {
            device_id,
            device_generation,
            since_ms: 1_790_000_000_000,
        };
        state
            .require_removed_device(&intent.device_id, intent.device_generation)
            .expect("the fixture device is revoked");
        // The quit came after the intent was written and before the cleanup finished.
        state
            .write_cleanup_intents(std::slice::from_ref(&intent))
            .unwrap();
        drop(state);
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(state.cleanup_intents(), vec![intent]);
        state.resume_device_cleanups().await;
        assert!(state.cleanup_intents().is_empty());
        assert!(!directory.path().join(INTENT_FILE).exists());
    }

    /// L5: a finished cleanup leaves no intent behind, for a revoked device too.
    #[tokio::test]
    async fn a_finished_cleanup_leaves_no_intent() {
        let directory = tempfile::tempdir().unwrap();
        let (device_id, device_generation) = revoked_device_fixture(directory.path()).await;
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(
            state
                .delete_device_messages(device_id, device_generation, CLEANUP_WINDOWS_MS[0])
                .await
                .unwrap(),
            0
        );
        assert!(state.cleanup_intents().is_empty());
        assert!(!directory.path().join(INTENT_FILE).exists());
    }
}

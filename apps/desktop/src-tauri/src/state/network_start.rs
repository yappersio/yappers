//! Starting the account network and retrying transient startup/restart failures.

use super::*;
use hub_core::sync::LockExt;

impl DesktopState {
    /// The startup worker remains available for transient replacement-start failures.
    /// Requests carry their generation so later settings, account changes and shutdown win.
    pub(crate) async fn keep_starting_network(&self, mut published: impl FnMut(u64)) {
        let mut retries = self.network_start_retry.subscribe();
        let mut retry_generation = None;
        loop {
            if let Some(revision) = self.start_network_if_current(retry_generation).await {
                published(revision);
            }
            if let Ok(Some(snapshot)) = self.prepare_friend_invite_if_network_running().await {
                published(snapshot.revision());
            }
            loop {
                let requested = *retries.borrow_and_update();
                let condition = self.network_condition();
                if let Some(generation) = requested
                    && self.network_generation_is_current(generation)
                    && condition.status == NetworkStatus::Starting
                    && condition.failure.is_some()
                {
                    published(self.revision());
                    let mut changes = self.network_generation.subscribe();
                    if self
                        .wait_network_start_retry(
                            generation,
                            AccountNetworkSupervisor::start_retry_delay(1),
                            &mut changes,
                        )
                        .await
                    {
                        retry_generation = Some(generation);
                        break;
                    }
                }
                if !matches!(self.until_shutdown(retries.changed()).await, Some(Ok(()))) {
                    return;
                }
            }
        }
    }

    pub(crate) fn foreground_changed(&self, foreground: bool) {
        let stopping = self.shutting_down.load(Ordering::Acquire);
        if !cfg!(any(target_os = "android", target_os = "ios")) && !foreground && !stopping {
            return;
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            if foreground && !stopping {
                *self.last_foreground.lock_unpoisoned() = Some(std::time::Instant::now());
            }
            self.app.set_mobile_background(!foreground && !stopping);
        }
        self.app.set_mailbox_foreground(foreground && !stopping);
    }

    /// H-3: flush what a suspension may lose and drop what it need not keep. Blocking, and it
    /// takes no host lock; the lifecycle event calls it on the blocking pool.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub(crate) fn prepare_for_background(&self) {
        self.app.prepare_for_background();
    }

    pub async fn start_network(&self) -> Option<u64> {
        self.start_network_if_current(None).await
    }

    async fn start_network_if_current(&self, retry_generation: Option<u64>) -> Option<u64> {
        if self.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        let generation = {
            let _operation = self.operations.write().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return None;
            }
            if let Some(expected) = retry_generation
                && (!self.network_generation_is_current(expected)
                    || self.network_condition().status != NetworkStatus::Starting
                    || self.network_condition().failure.is_none())
            {
                return None;
            }
            self.begin_network_generation()
        };
        // Test round 1, T30: nothing connects before the app password is
        // entered; `app_unlock` starts the network again.
        if self.app_password_keys_sealed() {
            return self.set_network_condition_for_generation(
                generation,
                NetworkCondition::healthy(NetworkStatus::WaitingForAccount),
            );
        }
        {
            let network = self.network.lock().await;
            if !network.is_configured() {
                return if self.network_condition().failure.is_some() {
                    None
                } else {
                    self.set_network_condition_for_generation(
                        generation,
                        NetworkCondition::healthy(NetworkStatus::Unconfigured),
                    )
                };
            }
        }
        let content_storage_open = self.content_blobs.lock().await.is_some();
        if !content_storage_open {
            match self.initialize_content_storage().await {
                Ok(report) => {
                    self.set_content_storage_degraded_for_generation(generation, report.degraded());
                }
                Err(error) => {
                    // SW-22: DMs, Spaces and presence do not wait for file
                    // storage. The network starts without it (files are
                    // refused as unavailable meanwhile), and
                    // `keep_opening_content_storage` opens it later.
                    tracing::warn!(
                        %error,
                        detail = ?error,
                        "desktop network: content storage did not open; the network starts without it"
                    );
                    self.set_content_storage_degraded_for_generation(generation, true);
                    self.network.lock().await.allow_start_without_content();
                }
            }
        }
        // R2-04: a device revoked elsewhere keeps its network stopped across app starts.
        if crate::network::local_device_revoked(&self.app) {
            return self.set_network_condition_for_generation(
                generation,
                NetworkCondition::failed(DesktopNetworkFailure::DeviceRevoked),
            );
        }
        let mut generation_changes = self.network_generation.subscribe();
        let mut revision = None;
        let mut start_failures = 0_u32;
        loop {
            if !self.network_generation_is_current(generation) {
                return revision;
            }
            if self.shutting_down.load(Ordering::Acquire) {
                return revision;
            }
            let account = *self.account.lock_unpoisoned();
            match account {
                StartupAccount::Ready(identity) => {
                    revision = self
                        .set_network_condition_for_generation(
                            generation,
                            NetworkCondition::healthy(NetworkStatus::Starting),
                        )
                        .or(revision);
                    let retry_after = {
                        let _transition = self.network_owner_transition.lock().await;
                        let mut network = self.network.lock().await;
                        if !self.network_generation_is_current(generation)
                            || !self.account_matches(identity.account_id())
                        {
                            return revision;
                        }
                        let (condition, retry_after) = match network
                            .ensure_running_for_session(Arc::clone(&self.app), generation)
                            .await
                        {
                            Ok(true) => (NetworkCondition::healthy(NetworkStatus::Ready), None),
                            Ok(false) => {
                                (NetworkCondition::healthy(NetworkStatus::Unconfigured), None)
                            }
                            // Swarm spam run 3: a transient failure is tried
                            // again after a backoff, so a device never stays
                            // offline until the app restarts.
                            Err(error) if error.is_transient() => {
                                start_failures = start_failures.saturating_add(1);
                                let delay =
                                    AccountNetworkSupervisor::start_retry_delay(start_failures);
                                tracing::warn!(
                                    reason = error.failure_class().as_code(),
                                    failures = start_failures,
                                    retry_in_ms =
                                        u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                                    ?error,
                                    "desktop network: the network did not start; it is tried again"
                                );
                                (
                                    NetworkCondition::retrying(DesktopNetworkFailure::Supervisor(
                                        error.failure_class(),
                                    )),
                                    Some(delay),
                                )
                            }
                            Err(error) => {
                                tracing::error!(
                                    reason = error.failure_class().as_code(),
                                    ?error,
                                    "desktop network: the network did not start; the failure is                                      permanent"
                                );
                                (
                                    NetworkCondition::failed(DesktopNetworkFailure::Supervisor(
                                        error.failure_class(),
                                    )),
                                    None,
                                )
                            }
                        };
                        revision = self
                            .set_network_condition_for_generation(generation, condition)
                            .or(revision);
                        // The start had the card adopt the chosen mailbox, if
                        // it could (plan slice M07i, test round 1, T39).
                        if condition.status == NetworkStatus::Ready {
                            self.push_settings.network_changed();
                            self.apply_poke_settings();
                        }
                        retry_after
                    };
                    if let Some(delay) = retry_after {
                        if !self
                            .wait_network_start_retry(generation, delay, &mut generation_changes)
                            .await
                        {
                            return revision;
                        }
                        continue;
                    }
                    if self
                        .begin_root_reconcile_restore(generation, identity)
                        .await
                    {
                        continue;
                    }
                    return revision;
                }
                StartupAccount::Recovering(identity) => {
                    revision = self
                        .set_network_condition_for_generation(
                            generation,
                            NetworkCondition::healthy(NetworkStatus::Starting),
                        )
                        .or(revision);
                    match self
                        .drive_relationship_recovery(generation, identity, &mut generation_changes)
                        .await
                    {
                        RecoveryDriveOutcome::Ready => continue,
                        RecoveryDriveOutcome::Retry => continue,
                        RecoveryDriveOutcome::Fatal => {
                            revision = self
                                .set_network_condition_for_generation(
                                    generation,
                                    NetworkCondition::healthy(NetworkStatus::WaitingForAccount),
                                )
                                .or(revision);
                            return revision;
                        }
                        RecoveryDriveOutcome::Stale => return revision,
                    }
                }
                StartupAccount::Restoring(account_id) => {
                    match self
                        .drive_account_restore(generation, account_id, &mut generation_changes)
                        .await
                    {
                        RecoveryDriveOutcome::Ready => continue,
                        _ => return revision,
                    }
                }
                StartupAccount::Uninitialized | StartupAccount::RecoveryRequired(_) => {
                    revision = self
                        .set_network_condition_for_generation(
                            generation,
                            NetworkCondition::healthy(NetworkStatus::WaitingForAccount),
                        )
                        .or(revision);
                    return revision;
                }
            }
        }
    }

    /// Waits `delay` before [`Self::start_network`] tries a transiently
    /// failed start again: `false`, at once, when the network generation
    /// moves on or shutdown begins (which publishes a new generation). The
    /// wait holds no lock.
    pub(super) async fn wait_network_start_retry(
        &self,
        generation: u64,
        delay: std::time::Duration,
        generation_changes: &mut tokio::sync::broadcast::Receiver<u64>,
    ) -> bool {
        let retry = tokio::time::sleep(delay);
        tokio::pin!(retry);
        loop {
            if !self.network_generation_is_current(generation)
                || self.shutting_down.load(Ordering::Acquire)
            {
                return false;
            }
            tokio::select! {
                biased;
                changed = generation_changes.recv() => match changed {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
                },
                () = &mut retry => {
                    return self.network_generation_is_current(generation)
                        && !self.shutting_down.load(Ordering::Acquire);
                }
            }
        }
    }
}

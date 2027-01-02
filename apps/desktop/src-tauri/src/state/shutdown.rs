//! Shutting the network and content storage down once, and the outcome it caches
//! (code review C22, moved from `state.rs` unchanged).

use super::*;
use hub_core::sync::LockExt;

impl DesktopState {
    pub async fn shutdown_network(&self) -> DesktopShutdownOutcome {
        self.shutdown_network_with_content_deadline(CONTENT_OPERATION_DRAIN_TIMEOUT)
            .await
    }

    pub(super) async fn shutdown_network_with_content_deadline(
        &self,
        operation_drain_timeout: Duration,
    ) -> DesktopShutdownOutcome {
        // Owner-approved 2026-11-30: a stopped app shares no activity, and the
        // going-offline states below carry none anyway.
        self.activity_status.clear();
        // Plan slice S44f: peers see this device go offline at once, its
        // going-offline states enqueued before the sessions end; best effort
        // and without waiting, so it costs the deadlines below nothing.
        self.app.scoped_rooms().go_offline();
        self.app.close_content_operations();
        let shutdown_generation = {
            let _operation = self.operations.write().await;
            self.shutting_down.store(true, Ordering::Release);
            self.begin_network_generation()
        };
        self.end_pending_pastes();
        self.app.lock_pending_account_restore();
        // Generation cancellation wakes the owner; acquiring its execution gate
        // waits until its transport and all retry children have joined.
        {
            let _restore = self.restore_execution.lock().await;
        }
        let _lifecycle = self.lifecycle_serialization.lock().await;
        let cached = self
            .terminal_shutdown_outcome
            .lock()
            .ok()
            .and_then(|outcome| *outcome);
        if let Some(outcome) = cached {
            return outcome;
        }
        let mut cancellation = ShutdownCancellationGuard {
            state: self,
            armed: true,
        };
        self.cancel_open_pairing_invitation();
        if !self.shutdown_joiner_pairing().await {
            let _ =
                self.record_shutdown_failure(DesktopNetworkFailure::JoinerPairingShutdown, false);
        }
        self.shutdown_voice().await;

        let content_operations_drained = self
            .app
            .wait_for_content_operations(tokio::time::Instant::now() + operation_drain_timeout)
            .await;
        // `self.operations` is not re-acquired here: `shutting_down` and the
        // network generation were already published atomically under the
        // first `self.operations` critical section above, before content
        // draining began. Every command family's commit phase revalidates
        // against that flag/generation (`network_operation_is_current`,
        // `device_binding_is_current`, or an explicit `shutting_down` check)
        // when it reacquires `self.operations`, so a command that read the
        // flag as clear before it flipped is rejected there regardless of
        // whether shutdown itself is still holding `self.operations` at that
        // moment. `network` and `content_blobs` each carry
        // their own `AsyncMutex`, so the teardown below is already serialized
        // against concurrent access to those resources without help from
        // `self.operations`. Holding `self.operations` through this whole
        // tail (as before M09) only blocked unrelated operations-only queries
        // - e.g. `recent_activity`, `activity_page` - behind the full teardown
        // for no correctness reason; see `start_network`, which bumps the same
        // generation under a brief `self.operations` hold and then runs its
        // own `network_owner_transition` + `network` work with it released.
        let (network_condition, network_clean) = {
            let _transition = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            network.set_lifecycle_generation(shutdown_generation);
            let configured = network.is_configured();
            match network.shutdown().await {
                Ok(_) if configured => (NetworkCondition::healthy(NetworkStatus::Stopped), true),
                Ok(_) => (NetworkCondition::healthy(NetworkStatus::Unconfigured), true),
                Err(crate::network::DesktopNetworkShutdownError::Supervisor(error)) => (
                    NetworkCondition::failed(DesktopNetworkFailure::Supervisor(
                        error.failure_class(),
                    )),
                    false,
                ),
                Err(
                    crate::network::DesktopNetworkShutdownError::Recovery(_)
                    | crate::network::DesktopNetworkShutdownError::Join(_),
                ) => (
                    NetworkCondition::failed(DesktopNetworkFailure::NetworkShutdown),
                    false,
                ),
            }
        };
        if !network_clean {
            let failure = network_condition
                .failure
                .unwrap_or(DesktopNetworkFailure::NetworkShutdown);
            let _ = self.record_shutdown_failure(failure, false);
        }
        #[cfg(test)]
        {
            let gate = { self.shutdown_teardown_gate.lock().await.clone() };
            if let Some(gate) = gate {
                gate.enter().await;
            }
        }
        let blob_storage_clean = if content_operations_drained {
            self.shutdown_content_storage().await.is_ok()
        } else {
            false
        };
        if content_operations_drained && !blob_storage_clean {
            let _ = self.record_shutdown_failure(DesktopNetworkFailure::ContentShutdown, true);
        }
        let recorded_failure = self.recorded_shutdown_failure();
        let clean = content_operations_drained
            && network_clean
            && blob_storage_clean
            && recorded_failure.is_none();
        let condition = if let Some(failure) = recorded_failure {
            NetworkCondition::failed(failure)
        } else if !content_operations_drained || !blob_storage_clean {
            NetworkCondition::failed(DesktopNetworkFailure::ContentShutdown)
        } else {
            network_condition
        };
        let outcome = DesktopShutdownOutcome {
            revision: self.set_shutdown_condition(
                condition,
                Some(!content_operations_drained || !blob_storage_clean),
            ),
            clean,
            content_operations_drained,
        };
        if content_operations_drained {
            self.cache_terminal_shutdown_outcome(outcome);
        }
        cancellation.armed = false;
        outcome
    }

    pub(crate) fn consume_shutdown_outcome(&self, outcome: Option<DesktopShutdownOutcome>) -> bool {
        let Some(outcome) = outcome else {
            let _ = self.record_shutdown_failure(DesktopNetworkFailure::ShutdownInterrupted, true);
            return false;
        };
        outcome.is_clean()
    }

    pub(super) fn record_shutdown_failure(
        &self,
        failure: DesktopNetworkFailure,
        content_storage_degraded: bool,
    ) -> Option<u64> {
        let selected = {
            let mut recorded = self.shutdown_failure.lock_unpoisoned();
            if recorded.is_none_or(|current| {
                shutdown_failure_priority(failure) > shutdown_failure_priority(current)
            }) {
                *recorded = Some(failure);
            }
            recorded.unwrap_or(failure)
        };
        self.set_shutdown_condition(
            NetworkCondition::failed(selected),
            content_storage_degraded.then_some(true),
        )
    }

    pub(super) fn recorded_shutdown_failure(&self) -> Option<DesktopNetworkFailure> {
        *self.shutdown_failure.lock_unpoisoned()
    }

    pub(super) fn cache_terminal_shutdown_outcome(&self, outcome: DesktopShutdownOutcome) {
        if let Ok(mut cached) = self.terminal_shutdown_outcome.lock()
            && cached.is_none()
        {
            *cached = Some(outcome);
        }
    }

    pub(super) async fn shutdown_content_storage(&self) -> Result<(), hub_net::BlobStoreError> {
        let audit_error = match self.content_reconciliation.lock().await.take() {
            Some(runtime) => runtime.shutdown().await.err(),
            None => None,
        };
        let blobs = self.content_blobs.lock().await.take();
        if let Some(blobs) = blobs {
            blobs.shutdown().await?;
        }
        if let Some(error) = audit_error {
            return Err(hub_net::BlobStoreError::Upstream {
                operation: "stop content reconciliation",
                detail: error.to_string(),
            });
        }
        hub_app::run_store_work(|| {
            self.app
                .store()
                .content_pins()
                .finish_reconciliation_session()
        })
        .map_err(|error| hub_net::BlobStoreError::Upstream {
            operation: "close content reconciliation",
            detail: error.to_string(),
        })
    }
}

pub(super) const fn shutdown_failure_priority(failure: DesktopNetworkFailure) -> u8 {
    match failure {
        DesktopNetworkFailure::Supervisor(_) | DesktopNetworkFailure::NetworkShutdown => 4,
        DesktopNetworkFailure::ShutdownInterrupted => 2,
        DesktopNetworkFailure::ContentShutdown | DesktopNetworkFailure::JoinerPairingShutdown => 1,
        _ => 4,
    }
}

use std::sync::atomic::Ordering;

use hub_app::DevicePairingReport;

use super::{
    ActivePairingStage, DesktopState, DesktopStateError, JoinerPairingAction,
    JoinerPairingAttemptError, JoinerPairingCompletion, JoinerPairingState, PairingFailureSnapshot,
    StartupAccount,
};
use hub_core::sync::LockExt;

impl DesktopState {
    fn activated_pairing_account(
        &self,
        identity: hub_store::LocalIdentity,
    ) -> (StartupAccount, bool) {
        match self.app.activate_local_account() {
            Ok(Some(identity)) => (StartupAccount::Ready(identity), true),
            _ => (StartupAccount::RecoveryRequired(Some(identity)), false),
        }
    }

    pub(super) fn finish_ready_pairing(&self) -> Result<JoinerPairingAction, DesktopStateError> {
        let identity = self
            .app
            .store()
            .local_identity()
            .map_err(|_| DesktopStateError::PairingRecovery)?
            .ok_or(DesktopStateError::PairingRecovery)?;
        let (account, account_ready) = self.activated_pairing_account(identity);
        *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? = account;
        *self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? = JoinerPairingState::Idle;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.snapshot_for(account, revision)
            .map(|snapshot| JoinerPairingAction::Snapshot {
                snapshot,
                account_ready,
            })
    }

    pub async fn finish_joiner_pairing(
        &self,
        attempt_id: u64,
        result: Result<DevicePairingReport, JoinerPairingAttemptError>,
    ) -> Option<JoinerPairingCompletion> {
        if let Err(error) = result.as_ref()
            && !error.is_cancelled()
        {
            tracing::info!(
                ?error,
                reason = ?error.failure(),
                "device pairing: the pairing stopped before this device was ready"
            );
        }
        // The listener has already shut down. Retire only an unbound expired
        // attempt, so Retry can start again without discarding authorization.
        if matches!(
            &result,
            Err(JoinerPairingAttemptError::Fresh(
                hub_app::DevicePairingError::Timeout
            ))
        ) {
            let expired = self
                .joiner_pairing
                .lock()
                .ok()
                .and_then(|pairing| match &*pairing {
                    JoinerPairingState::Active(active) if active.attempt_id == attempt_id => {
                        Some(active.session_id)
                    }
                    _ => None,
                });
            if let Some(session) = expired {
                let discard = self
                    .app
                    .store()
                    .discard_unbound_pairing(session)
                    .unwrap_or(false)
                    || self
                        .app
                        .store()
                        .current_pairing_attempt()
                        .ok()
                        .flatten()
                        .is_some_and(|current| {
                            current.session_id == session
                                && current.discarding
                                && !current.authorization_bound
                        });
                if discard {
                    // A cleanup failure stays visible in the recovery projection below.
                    let _ = self.app.store().finish_pairing_discard(session).await;
                }
            }
        }
        let _operation = self.operations.write().await;
        let mut account = self.account.lock_unpoisoned();
        let mut pairing = self.joiner_pairing.lock_unpoisoned();
        let JoinerPairingState::Active(active) = &*pairing else {
            return None;
        };
        if active.attempt_id != attempt_id {
            return None;
        }
        // The owner has stopped and no longer accesses the store. Release
        // its slot under the state lock before publishing Idle or Recovery.
        // A refresh or shutdown that already took it still awaits task_done.
        self.joiner_pairing_task.lock_unpoisoned().take();
        let session_id = active.session_id;

        let discard_started = active.stage == ActivePairingStage::Cancelling;
        let interrupted = || JoinerPairingState::DiscardRequired {
            session_id,
            discard_started,
            reason: PairingFailureSnapshot::Failed,
        };
        let mut account_ready = false;
        match self.app.pairing_recovery_status() {
            Ok(Some(recovery)) => {
                *pairing = JoinerPairingState::from_recovery(Some(recovery));
                if recovery.session_id == session_id
                    && let Some(error) = result.as_ref().err()
                {
                    match &mut *pairing {
                        JoinerPairingState::Recovery { reason, .. }
                        | JoinerPairingState::DiscardRequired { reason, .. } => {
                            *reason = error.failure()
                        }
                        _ => {}
                    }
                }
            }
            Err(_) => *pairing = interrupted(),
            Ok(None) => match self.app.store().local_identity() {
                Err(_) => *pairing = interrupted(),
                Ok(Some(identity)) => {
                    let activated = self.activated_pairing_account(identity);
                    *account = activated.0;
                    account_ready = activated.1;
                    *pairing = JoinerPairingState::Idle;
                }
                Ok(None)
                    if result
                        .as_ref()
                        .is_err_and(JoinerPairingAttemptError::is_cancelled) =>
                {
                    *pairing = JoinerPairingState::Idle;
                }
                Ok(None) => {
                    *pairing = JoinerPairingState::Failed {
                        session_id,
                        reason: result
                            .as_ref()
                            .err()
                            .map_or(PairingFailureSnapshot::Failed, |error| error.failure()),
                    }
                }
            },
        }
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Some(JoinerPairingCompletion {
            revision,
            account_ready,
        })
    }
}

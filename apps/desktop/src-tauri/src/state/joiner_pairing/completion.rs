use std::sync::atomic::Ordering;

use hub_app::DevicePairingReport;

use super::{
    ActivePairingStage, DesktopState, DesktopStateError, JoinerPairingAction,
    JoinerPairingAttemptError, JoinerPairingCompletion, JoinerPairingState, PairingFailureSnapshot,
    StartupAccount,
};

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
        self.build_snapshot(account, revision)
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
        let _operation = self.operations.lock().await;
        let mut account = self.account.lock().ok()?;
        let mut pairing = self.joiner_pairing.lock().ok()?;
        let JoinerPairingState::Active(active) = &*pairing else {
            return None;
        };
        if active.attempt_id != attempt_id {
            return None;
        }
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

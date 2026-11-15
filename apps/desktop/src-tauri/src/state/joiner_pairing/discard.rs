use std::sync::{Arc, atomic::Ordering};

use hub_core::ids::PairingSessionId;

use super::{
    ActivePairingStage, CancelReason, DesktopState, DesktopStateError, JoinerPairingAction,
    JoinerPairingAttempt, JoinerPairingState,
};

pub(super) fn parse_session_id(value: &str) -> Result<PairingSessionId, DesktopStateError> {
    if value.len() != 32 {
        return Err(DesktopStateError::PairingNotActive);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DesktopStateError::PairingNotActive)?;
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| DesktopStateError::PairingNotActive)?;
    if bytes == [0; 16] {
        return Err(DesktopStateError::PairingNotActive);
    }
    Ok(PairingSessionId::from_bytes(bytes))
}

impl DesktopState {
    pub async fn cancel_joiner_pairing(
        &self,
        expected_session_id: &str,
    ) -> Result<JoinerPairingAction, DesktopStateError> {
        let expected = parse_session_id(expected_session_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingNotActive);
        }
        let _operation = self.operations.write().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingNotActive);
        }
        let account = self.require_uninitialized_account()?;
        {
            let mut pairing = self
                .joiner_pairing
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            if pairing.session_id() != Some(expected) {
                return Err(DesktopStateError::PairingNotActive);
            }
            if let JoinerPairingState::Active(active) = &mut *pairing {
                if active.stage != ActivePairingStage::Cancelling {
                    if active.stage == ActivePairingStage::Comparing
                        && let Some(comparison) = active.comparison.as_ref()
                    {
                        let _ = comparison.answer(hub_app::PairingComparisonDecision::Mismatch);
                    }
                    if let Some(cancel) = active.cancel.take() {
                        let _ = cancel.send(());
                    }
                    active.pairing_code = None;
                    active.stage = ActivePairingStage::Cancelling;
                }
                drop(pairing);
                let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
                return self.build_snapshot(account, revision).map(|snapshot| {
                    JoinerPairingAction::Snapshot {
                        snapshot,
                        account_ready: false,
                    }
                });
            }
            // A starting recovery already has a known session id (it is
            // seeded from the prior `Recovery` state at reservation time).
            // Marking this a `User` cancel makes the in-flight `start()`
            // call, once it reaches its final revalidation, destructively
            // discard itself through the normal cancel path — matching
            // cancelling an `Active` recovery today — rather than the
            // resumability-preserving path shutdown uses. The rendered
            // snapshot keeps showing the same recovery fields until then.
            if let JoinerPairingState::Starting(starting) = &mut *pairing {
                starting.cancelled = Some(CancelReason::User);
                drop(pairing);
                let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
                return self.build_snapshot(account, revision).map(|snapshot| {
                    JoinerPairingAction::Snapshot {
                        snapshot,
                        account_ready: false,
                    }
                });
            }
        }
        self.reap_pairing_task().await?;
        let persisted = self
            .app
            .pairing_recovery_status()
            .map_err(|_| DesktopStateError::PairingRecovery)?;
        if let Some(status) = persisted {
            if status.session_id != expected {
                return Err(DesktopStateError::PairingNotActive);
            }
            self.app
                .store()
                .request_pairing_discard(expected)
                .map_err(|_| DesktopStateError::PairingRecovery)?;
            self.activate_pairing(
                account,
                JoinerPairingAttempt::Discard {
                    app: Arc::clone(&self.app),
                    session_id: expected,
                },
                None,
                0,
                ActivePairingStage::Cancelling,
            )
            .map(JoinerPairingAction::Started)
        } else {
            if self
                .app
                .store()
                .local_identity()
                .map_err(|_| DesktopStateError::PairingRecovery)?
                .is_some()
            {
                return Err(DesktopStateError::PairingNotActive);
            }
            let mut pairing = self
                .joiner_pairing
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            if !matches!(&*pairing, JoinerPairingState::Failed { session_id, .. } if *session_id == expected)
            {
                return Err(DesktopStateError::PairingNotActive);
            }
            *pairing = JoinerPairingState::Idle;
            drop(pairing);
            let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            self.build_snapshot(account, revision)
                .map(|snapshot| JoinerPairingAction::Snapshot {
                    snapshot,
                    account_ready: false,
                })
        }
    }
}

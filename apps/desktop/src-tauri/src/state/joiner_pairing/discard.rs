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

fn allow_dormant_discard(
    status: &hub_app::PairingRecoveryStatus,
    confirmed_installed: bool,
) -> bool {
    use hub_store::PairingBootstrapStage;
    match (status.kind, status.stage) {
        (_, Some(PairingBootstrapStage::Ready)) => false,
        (hub_app::PairingRecoveryKind::Resumable, Some(_)) => confirmed_installed,
        _ => !confirmed_installed,
    }
}

#[test]
fn review_installed_recovery_requires_explicit_return_and_protects_ready() {
    use hub_store::PairingBootstrapStage;
    let mut status = hub_app::PairingRecoveryStatus {
        session_id: PairingSessionId::from_bytes([17; 16]),
        account_id: Some(hub_core::ids::AccountId::from_bytes([8; 32])),
        kind: hub_app::PairingRecoveryKind::Resumable,
        stage: None,
    };
    for stage in [
        PairingBootstrapStage::CatchingUp,
        PairingBootstrapStage::HistoryUnavailable,
    ] {
        status.stage = Some(stage);
        assert!(!allow_dormant_discard(&status, false));
        assert!(allow_dormant_discard(&status, true));
    }
    status.stage = Some(PairingBootstrapStage::Ready);
    assert!(!allow_dormant_discard(&status, true));
    status.stage = None;
    assert!(!allow_dormant_discard(&status, true));
}

impl DesktopState {
    pub async fn cancel_joiner_pairing(
        &self,
        expected_session_id: &str,
    ) -> Result<JoinerPairingAction, DesktopStateError> {
        self.stop_joiner_pairing(expected_session_id, false).await
    }

    pub(crate) async fn stop_joiner_pairing(
        &self,
        expected_session_id: &str,
        confirmed_installed: bool,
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
            // A confirmation belongs only to the installed, stopped session
            // that asked for it. It cannot cancel a concurrent resume.
            if confirmed_installed
                && !matches!(
                    &*pairing,
                    JoinerPairingState::Recovery { stage: Some(_), .. }
                )
            {
                return Err(DesktopStateError::PairingNotActive);
            }
            if let JoinerPairingState::Active(active) = &mut *pairing {
                if active.stage != ActivePairingStage::Cancelling {
                    if active.stage == ActivePairingStage::Comparing
                        && !active
                            .comparing
                            .as_ref()
                            .is_some_and(|words| words.confirmed)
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
                return self.snapshot_for(account, revision).map(|snapshot| {
                    JoinerPairingAction::Snapshot {
                        snapshot,
                        account_ready: false,
                    }
                });
            }
            // A return to setup during recovery start is explicit. Resolution
            // must still preserve a bootstrap installed before the request.
            if let JoinerPairingState::Starting(starting) = &mut *pairing {
                starting.cancelled = Some(CancelReason::User);
                drop(pairing);
                let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
                return self.snapshot_for(account, revision).map(|snapshot| {
                    JoinerPairingAction::Snapshot {
                        snapshot,
                        account_ready: false,
                    }
                });
            }
        }
        let persisted = self
            .app
            .pairing_recovery_status()
            .map_err(|_| DesktopStateError::PairingRecovery)?;
        if let Some(status) = persisted {
            if status.session_id != expected {
                return Err(DesktopStateError::PairingNotActive);
            }
            if !allow_dormant_discard(&status, confirmed_installed) {
                return Err(DesktopStateError::PairingRecovery);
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
            self.snapshot_for(account, revision)
                .map(|snapshot| JoinerPairingAction::Snapshot {
                    snapshot,
                    account_ready: false,
                })
        }
    }
}

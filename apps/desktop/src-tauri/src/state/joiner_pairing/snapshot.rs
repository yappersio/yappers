use std::fmt;

use hub_app::{PairingRecoveryKind, PairingRecoveryStatus};
use hub_core::ids::PairingSessionId;
use hub_store::PairingBootstrapStage;
use serde::{Serialize, Serializer};
use zeroize::Zeroizing;

use super::{ActivePairingStage, JoinerPairingState, StartingKind};

impl JoinerPairingState {
    pub(in crate::state) fn from_recovery(status: Option<PairingRecoveryStatus>) -> Self {
        let Some(status) = status else {
            return Self::Idle;
        };
        match status.kind {
            PairingRecoveryKind::Resumable => Self::Recovery {
                session_id: status.session_id,
                stage: status.stage,
                reason: if status.stage == Some(PairingBootstrapStage::HistoryUnavailable) {
                    PairingFailureSnapshot::SourceUnavailable
                } else {
                    PairingFailureSnapshot::Interrupted
                },
            },
            PairingRecoveryKind::DiscardRequired | PairingRecoveryKind::Discarding => {
                Self::DiscardRequired {
                    session_id: status.session_id,
                    discard_started: status.kind == PairingRecoveryKind::Discarding,
                    reason: PairingFailureSnapshot::Interrupted,
                }
            }
        }
    }

    pub(super) fn session_id(&self) -> Option<PairingSessionId> {
        match self {
            Self::Idle => None,
            Self::Starting(starting) => match &starting.kind {
                StartingKind::Fresh => None,
                StartingKind::Recovery { session_id, .. } => Some(*session_id),
            },
            Self::Active(active) => Some(active.session_id),
            Self::Recovery { session_id, .. }
            | Self::DiscardRequired { session_id, .. }
            | Self::Failed { session_id, .. } => Some(*session_id),
        }
    }

    pub(super) fn snapshot(&self) -> Option<JoinerPairingSnapshot> {
        let session_id = data_encoding::HEXLOWER.encode(self.session_id()?.as_bytes());
        Some(match self {
            Self::Idle => return None,
            Self::Active(active) => match active.stage {
                ActivePairingStage::Waiting => JoinerPairingSnapshot::Waiting {
                    session_id,
                    pairing_code: active
                        .pairing_code
                        .as_ref()
                        .expect("waiting pairing retains its code")
                        .long
                        .clone(),
                    short_code: active
                        .pairing_code
                        .as_ref()
                        .and_then(|code| code.short.clone()),
                    expires_at_ms: active.expires_at_ms,
                    replaced_previous_session: active.replaced_previous_session,
                },
                ActivePairingStage::Connecting => JoinerPairingSnapshot::Connecting { session_id },
                ActivePairingStage::Comparing => {
                    let comparing = active
                        .comparing
                        .as_ref()
                        .expect("comparing pairing retains its words");
                    JoinerPairingSnapshot::Comparing {
                        session_id,
                        words: comparing.words.clone(),
                        approver_account_id: comparing.approver_account_id.clone(),
                        approver_display_name: comparing.approver_display_name.clone(),
                        expires_at_ms: comparing.expires_at_ms,
                        confirmed: comparing.confirmed,
                    }
                }
                ActivePairingStage::CatchingUp => JoinerPairingSnapshot::CatchingUp { session_id },
                ActivePairingStage::Installing => JoinerPairingSnapshot::Installing { session_id },
                ActivePairingStage::Cancelling => JoinerPairingSnapshot::Cancelling { session_id },
            },
            // Fresh starting reservations short-circuit above via
            // `self.session_id()? == None`, matching today's "no waiting
            // code yet" rendering. A starting recovery keeps rendering its
            // prior recovery snapshot fields while it starts in the
            // background.
            Self::Starting(starting) => {
                let StartingKind::Recovery { stage, reason, .. } = &starting.kind else {
                    unreachable!("fresh starting has no session id to reach this arm")
                };
                JoinerPairingSnapshot::Recovery {
                    session_id,
                    history_unavailable: *stage == Some(PairingBootstrapStage::HistoryUnavailable),
                    bootstrap_pending: stage.is_none(),
                    reason: *reason,
                }
            }
            Self::Recovery { stage, reason, .. } => JoinerPairingSnapshot::Recovery {
                session_id,
                history_unavailable: *stage == Some(PairingBootstrapStage::HistoryUnavailable),
                bootstrap_pending: stage.is_none(),
                reason: *reason,
            },
            Self::DiscardRequired {
                discard_started,
                reason,
                ..
            } => JoinerPairingSnapshot::DiscardRequired {
                session_id,
                discard_started: *discard_started,
                reason: *reason,
            },
            Self::Failed { reason, .. } => JoinerPairingSnapshot::Failed {
                session_id,
                reason: *reason,
            },
        })
    }
}

#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum JoinerPairingSnapshot {
    Waiting {
        session_id: String,
        #[serde(serialize_with = "serialize_pairing_code")]
        pairing_code: Zeroizing<String>,
        /// UX-2: the `XXXXX-XXXXX` short code standing for `pairing_code`, or null.
        short_code: Option<String>,
        expires_at_ms: u64,
        /// UI notice only; this is never part of signed pairing authority.
        replaced_previous_session: bool,
    },
    Connecting {
        session_id: String,
    },
    Comparing {
        session_id: String,
        words: [String; 4],
        approver_account_id: String,
        approver_display_name: Option<String>,
        expires_at_ms: u64,
        confirmed: bool,
    },
    CatchingUp {
        session_id: String,
    },
    Installing {
        session_id: String,
    },
    Cancelling {
        session_id: String,
    },
    Recovery {
        session_id: String,
        history_unavailable: bool,
        /// No bootstrap proves authorization yet; explicit Cancel can return to setup.
        bootstrap_pending: bool,
        reason: PairingFailureSnapshot,
    },
    DiscardRequired {
        session_id: String,
        discard_started: bool,
        reason: PairingFailureSnapshot,
    },
    Failed {
        session_id: String,
        reason: PairingFailureSnapshot,
    },
}

impl fmt::Debug for JoinerPairingSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Waiting { expires_at_ms, .. } => formatter
                .debug_struct("Waiting")
                .field("pairing_code", &"[REDACTED]")
                .field("expires_at_ms", expires_at_ms)
                .finish(),
            Self::Comparing { confirmed, .. } => formatter
                .debug_struct("Comparing")
                .field("words", &"[REDACTED]")
                .field("confirmed", confirmed)
                .finish(),
            Self::Connecting { .. } => formatter.write_str("Connecting"),
            Self::CatchingUp { .. } => formatter.write_str("CatchingUp"),
            Self::Installing { .. } => formatter.write_str("Installing"),
            Self::Cancelling { .. } => formatter.write_str("Cancelling"),
            Self::Recovery {
                history_unavailable,
                reason,
                ..
            } => formatter
                .debug_struct("Recovery")
                .field("history_unavailable", history_unavailable)
                .field("reason", reason)
                .finish(),
            Self::DiscardRequired {
                discard_started,
                reason,
                ..
            } => formatter
                .debug_struct("DiscardRequired")
                .field("discard_started", discard_started)
                .field("reason", reason)
                .finish(),
            Self::Failed { reason, .. } => formatter
                .debug_struct("Failed")
                .field("reason", reason)
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PairingFailureSnapshot {
    TimedOut,
    SourceUnavailable,
    /// P-DEVICE-CAP: the account already has its most devices; the approver
    /// refused, and the attempt was discarded once, in `hub_app`.
    DeviceLimit,
    WordsMismatch,
    WordsRejected,
    /// The words matched, but this device's keystore refused to keep its keys.
    KeystoreUnavailable,
    WordsTimedOut,
    InvitationEnded,
    InvitationExpired,
    InvitationUnreachable,
    Interrupted,
    /// 0.0.1 test #80: a device refused part of the catch-up; resuming retries it.
    SyncRefused,
    Withdrawn,
    Failed,
}

fn serialize_pairing_code<S>(code: &Zeroizing<String>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(code.as_str())
}

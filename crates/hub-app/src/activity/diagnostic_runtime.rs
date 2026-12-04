use std::sync::Arc;

use hub_core::ids::AccountId;
use hub_core::time::unix_now_ms_saturating;
use hub_net::{
    HubProtocol, HubTransportDiagnosticEvent, HubTransportDiagnosticEvents,
    HubTransportDiagnosticOutcome,
};
use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol,
};
use tokio::{
    sync::{
        broadcast::error::{RecvError, TryRecvError},
        oneshot,
    },
    task::JoinHandle,
};

use crate::HubApp;

type Clock = fn() -> u64;

#[derive(Debug)]
pub struct LocalDiagnosticRuntime {
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl LocalDiagnosticRuntime {
    #[must_use]
    pub fn spawn(
        app: Arc<HubApp>,
        account_id: AccountId,
        events: &HubTransportDiagnosticEvents,
    ) -> Self {
        Self::spawn_with_clock(app, account_id, events, unix_now_ms_saturating)
    }

    fn spawn_with_clock(
        app: Arc<HubApp>,
        account_id: AccountId,
        events: &HubTransportDiagnosticEvents,
        clock: Clock,
    ) -> Self {
        let mut receiver = events.subscribe();
        let (shutdown, mut shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    _ = &mut shutdown_rx => {
                        loop {
                            match receiver.try_recv() {
                                Ok(event) => persist_event(&app, account_id, clock, event),
                                Err(TryRecvError::Lagged(_)) => continue,
                                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                            }
                        }
                        break;
                    },
                    received = receiver.recv() => match received {
                        Ok(event) => event,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    },
                };
                persist_event(&app, account_id, clock, event);
            }
        });
        Self {
            shutdown: Some(shutdown),
            task,
        }
    }

    pub async fn shutdown(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        let _ = self.task.await;
    }
}

fn persist_event(
    app: &HubApp,
    account_id: AccountId,
    clock: Clock,
    event: HubTransportDiagnosticEvent,
) {
    let _ = app
        .activity()
        .record_local_diagnostic(account_id, clock(), local_observation(event));
}

fn local_observation(event: HubTransportDiagnosticEvent) -> LocalDiagnosticObservation {
    LocalDiagnosticObservation {
        direction: LocalDiagnosticDirection::Inbound,
        protocol: match event.protocol {
            HubProtocol::FriendRequest => LocalDiagnosticProtocol::FriendRequest,
            HubProtocol::FriendPacket => LocalDiagnosticProtocol::FriendPacket,
            HubProtocol::DeviceSync => LocalDiagnosticProtocol::DeviceSync,
            HubProtocol::DmHistory | HubProtocol::DmHistoryShare => {
                LocalDiagnosticProtocol::DmHistory
            }
            HubProtocol::ProfilePhoto => LocalDiagnosticProtocol::ProfilePhoto,
            HubProtocol::StickerPack | HubProtocol::BotAdd => {
                LocalDiagnosticProtocol::ContentProvider
            }
            HubProtocol::AccountBackup => LocalDiagnosticProtocol::AccountBackup,
            HubProtocol::Pairing => LocalDiagnosticProtocol::Pairing,
            // A device never serves link previews; the mailbox host's service is a mailbox's.
            HubProtocol::Mailbox | HubProtocol::LinkPreview => LocalDiagnosticProtocol::Mailbox,
            HubProtocol::DeviceCatalog => LocalDiagnosticProtocol::DeviceCatalog,
            HubProtocol::PeerGovernance => LocalDiagnosticProtocol::PeerGovernance,
            HubProtocol::ManifestRefresh => LocalDiagnosticProtocol::ManifestRefresh,
            HubProtocol::LiveAudio => LocalDiagnosticProtocol::LiveAudio,
            HubProtocol::AccountRecoveryPaged => LocalDiagnosticProtocol::AccountRecovery,
            HubProtocol::FriendRecovery => LocalDiagnosticProtocol::AccountRecovery,
            HubProtocol::RestoreRendezvous => LocalDiagnosticProtocol::AccountRecovery,
        },
        outcome: match event.outcome {
            HubTransportDiagnosticOutcome::Malformed => LocalDiagnosticOutcome::Malformed,
            HubTransportDiagnosticOutcome::TimedOut => LocalDiagnosticOutcome::TimedOut,
            HubTransportDiagnosticOutcome::TransportError => LocalDiagnosticOutcome::TransportError,
        },
        byte_count: event.byte_count,
        provider_detail: None,
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;

    use super::*;

    fn fixed_time() -> u64 {
        9_000
    }

    #[tokio::test]
    async fn runtime_persists_redacted_transport_event() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let account_id = AccountId::from_bytes([55; 32]);
        let events = HubTransportDiagnosticEvents::channel();
        let runtime = LocalDiagnosticRuntime::spawn_with_clock(
            Arc::clone(&app),
            account_id,
            &events,
            fixed_time,
        );

        events.emit(HubTransportDiagnosticEvent {
            protocol: HubProtocol::FriendRequest,
            outcome: HubTransportDiagnosticOutcome::Malformed,
            byte_count: 17,
        });
        runtime.shutdown().await;

        let record = app
            .activity()
            .recent_local_diagnostics(account_id, 1)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(record.occurred_at_ms, fixed_time());
        assert_eq!(
            record.observation,
            LocalDiagnosticObservation {
                direction: LocalDiagnosticDirection::Inbound,
                protocol: LocalDiagnosticProtocol::FriendRequest,
                outcome: LocalDiagnosticOutcome::Malformed,
                byte_count: 17,
                provider_detail: None,
            }
        );
    }
}

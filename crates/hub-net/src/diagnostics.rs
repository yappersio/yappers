use tokio::sync::broadcast;

use crate::{FrameIoError, HubProtocol};

const TRANSPORT_DIAGNOSTIC_CAPACITY: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubTransportDiagnosticOutcome {
    Malformed,
    TimedOut,
    TransportError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HubTransportDiagnosticEvent {
    pub protocol: HubProtocol,
    pub outcome: HubTransportDiagnosticOutcome,
    pub byte_count: u64,
}

impl HubTransportDiagnosticEvent {
    pub(crate) const fn transport_error(protocol: HubProtocol) -> Self {
        Self {
            protocol,
            outcome: HubTransportDiagnosticOutcome::TransportError,
            byte_count: 0,
        }
    }

    pub(crate) fn frame_error(
        protocol: HubProtocol,
        error: &FrameIoError,
        byte_count: u64,
    ) -> Self {
        let outcome = match error {
            FrameIoError::ReadTimeout | FrameIoError::WriteTimeout => {
                HubTransportDiagnosticOutcome::TimedOut
            }
            FrameIoError::UnexpectedMessageType { .. }
            | FrameIoError::Frame(_)
            | FrameIoError::Canonical(_) => HubTransportDiagnosticOutcome::Malformed,
            FrameIoError::ReadHeader(_) | FrameIoError::ReadBody(_) | FrameIoError::Write(_) => {
                HubTransportDiagnosticOutcome::TransportError
            }
            FrameIoError::Resource(_) => HubTransportDiagnosticOutcome::TransportError,
        };
        Self {
            protocol,
            outcome,
            byte_count,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HubTransportDiagnosticEvents {
    sender: broadcast::Sender<HubTransportDiagnosticEvent>,
}

impl HubTransportDiagnosticEvents {
    #[must_use]
    pub fn channel() -> Self {
        let (sender, _) = broadcast::channel(TRANSPORT_DIAGNOSTIC_CAPACITY);
        Self { sender }
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<HubTransportDiagnosticEvent> {
        self.sender.subscribe()
    }

    pub fn emit(&self, event: HubTransportDiagnosticEvent) {
        let _ = self.sender.send(event);
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::broadcast::error::TryRecvError;

    use super::*;

    #[test]
    fn diagnostic_channel_is_bounded_and_nonblocking() {
        let events = HubTransportDiagnosticEvents::channel();
        let mut receiver = events.subscribe();
        let event = HubTransportDiagnosticEvent::transport_error(HubProtocol::FriendPacket);

        for _ in 0..=TRANSPORT_DIAGNOSTIC_CAPACITY {
            events.emit(event);
        }

        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Lagged(1))));
        assert_eq!(receiver.try_recv().unwrap(), event);
    }
}

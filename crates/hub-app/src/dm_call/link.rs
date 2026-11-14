//! One ring of a DM call on its connection (see `dm_call.rs`'s module doc):
//! a task that carries the call signals both ways until its call hands it
//! the call's media, then runs that media on the same connection.

use std::time::Duration;

use hub_net::live_audio::{
    CallSignal, CallSignalError, CallSignalReader, LiveAudioSession, write_call_signal,
};
use iroh::endpoint::VarInt;
use tokio::{sync::mpsc, time::timeout};

use crate::{HubAudioAuthority, LiveAudioMediaIo, LiveAudioTransportError, run_live_audio_session};

/// How long the writer of a final signal waits for its reader to close the
/// connection.
const RING_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// The connection close code of a ring that ended before media.
const RING_CLOSE_CODE: u32 = 0;

/// A link's id within its call.
pub(super) type LinkId = u64;

/// Where a link reports to its call.
pub(super) type LinkEvents = mpsc::UnboundedSender<(LinkId, LinkEvent)>;

/// A ring's connection: an admitted live-audio session, or (tests) an
/// in-memory pair.
// Production owns one live session inline; the smaller alternative exists only in test transports.
#[allow(clippy::large_enum_variant)]
pub(crate) enum RingSession {
    Live(LiveAudioSession<HubAudioAuthority>),
    #[cfg(test)]
    Memory(super::memory::MemoryRing),
}
impl RingSession {
    pub(super) fn authority(&self) -> Option<&HubAudioAuthority> {
        match self {
            Self::Live(session) => Some(session.authorization()),
            #[cfg(test)]
            Self::Memory(_) => None,
        }
    }
}

pub(super) enum LinkCommand {
    Signal(CallSignal),
    /// Caller: sends `CONNECT`, then runs the call's media on this link.
    Connect(LiveAudioMediaIo),
    /// Callee, after `CONNECT`: runs the call's media on this link.
    Media(LiveAudioMediaIo),
}

pub(super) enum LinkEvent {
    Signal(CallSignal),
    /// The connection closed or failed before media started.
    Closed,
    /// The media ended; `failed` when it never started because this device
    /// still had another voice session.
    MediaEnded {
        failed: bool,
        authority_changed: bool,
    },
}

/// Starts `session`'s link task, reporting to `events` under `id`. Dropping
/// the returned sender before media ends the ring without a signal.
pub(super) fn spawn(
    id: LinkId,
    session: RingSession,
    events: LinkEvents,
) -> mpsc::UnboundedSender<LinkCommand> {
    let (commands, receiver) = mpsc::unbounded_channel();
    match session {
        RingSession::Live(session) => {
            tokio::spawn(run_live(id, session, receiver, events));
        }
        #[cfg(test)]
        RingSession::Memory(ring) => {
            tokio::spawn(super::memory::run(id, ring, receiver, events));
        }
    }
    commands
}

/// Answers a ring with the final `signal` and ends it, without a call:
/// `BUSY`, or `DECLINE` before any `RINGING` for a caller still cooling down
/// (US-04).
pub(super) fn answer(session: RingSession, signal: CallSignal) {
    debug_assert!(signal.is_final());
    match session {
        RingSession::Live(mut session) => {
            tokio::spawn(async move {
                if let Some(control) = session.control_mut()
                    && write_call_signal(control, signal).await.is_ok()
                {
                    finish_ring(&mut session).await;
                }
                close(&session);
            });
        }
        #[cfg(test)]
        RingSession::Memory(ring) => ring.answer(signal),
    }
}

/// Media control frames follow `CONNECT` on the same stream, so the link
/// reads no signal after it: the caller's link runs media right after
/// writing it, and the callee's waits for its media once it read it.
async fn run_live(
    id: LinkId,
    mut session: LiveAudioSession<HubAudioAuthority>,
    mut commands: mpsc::UnboundedReceiver<LinkCommand>,
    events: LinkEvents,
) {
    let mut seen = SignalGate::default();
    let mut signals = CallSignalReader::default();
    let media = loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(LinkCommand::Signal(signal)) => {
                    if matches!(signal,CallSignal::Accept) && authority_lost(&session,id,&events) {
                        close(&session);return;
                    }
                    let written = match session.control_mut() {
                        Some(control) => write_call_signal(control, signal).await,
                        None => Err(CallSignalError::Finished),
                    };
                    if written.is_err() {
                        let _ = events.send((id, LinkEvent::Closed));
                        close(&session);
                        return;
                    }
                    if signal.is_final() {
                        finish_ring(&mut session).await;
                        close(&session);
                        return;
                    }
                }
                Some(LinkCommand::Connect(media)) => {
                    if authority_lost(&session,id,&events) {close(&session);return;}
                    let written = match session.control_mut() {
                        Some(control) => write_call_signal(control, CallSignal::Connect).await,
                        None => Err(CallSignalError::Finished),
                    };
                    if written.is_err() {
                        let _ = events.send((id, LinkEvent::Closed));
                        close(&session);
                        return;
                    }
                    break media;
                }
                Some(LinkCommand::Media(media)) => {
                    if authority_lost(&session,id,&events) {close(&session);return;}
                    break media;
                }
                None => {
                    close(&session);
                    return;
                }
            },
            signal = read_signal(&mut signals, &mut session) => {
                let Ok(signal) = signal else {
                    let _ = events.send((id, LinkEvent::Closed));
                    close(&session);
                    return;
                };
                if !seen.admit(signal) {
                    continue;
                }
                let _ = events.send((id, LinkEvent::Signal(signal)));
                if signal.is_final() {
                    close(&session);
                    return;
                }
                if signal == CallSignal::Connect {
                    match commands.recv().await {
                        Some(LinkCommand::Media(media)) => {
                            if authority_lost(&session,id,&events) {close(&session);return;}
                            break media;
                        }
                        _ => {
                            close(&session);
                            return;
                        }
                    }
                }
            }
        }
    };
    let outcome = run_live_audio_session(session, media).await;
    let failed = matches!(outcome, Err(LiveAudioTransportError::VoiceSessionActive));
    let authority_changed = matches!(outcome,Ok(ref report) if report.end==crate::LiveAudioSessionEnd::AuthorityChanged);
    let _ = events.send((
        id,
        LinkEvent::MediaEnded {
            failed,
            authority_changed,
        },
    ));
}

/// The signal kinds a link already reported: an honest peer sends each at most once, so a
/// repeat is dropped before it reaches the call and its store reads (code review
/// app-sync-dm #8). The call's events are thereby bounded by the kinds per link.
#[derive(Default)]
struct SignalGate(u8);
impl SignalGate {
    fn admit(&mut self, signal: CallSignal) -> bool {
        let bit = 1_u8 << (signal.code() % 8);
        let fresh = self.0 & bit == 0;
        self.0 |= bit;
        fresh
    }
}

fn authority_lost(
    session: &LiveAudioSession<HubAudioAuthority>,
    id: LinkId,
    events: &LinkEvents,
) -> bool {
    if session.authorization().revalidate().is_ok() {
        return false;
    }
    let _ = events.send((
        id,
        LinkEvent::MediaEnded {
            failed: false,
            authority_changed: true,
        },
    ));
    true
}

/// The next signal on `session`'s control stream; cancel-safe because the
/// reader keeps a skipped body's remaining bytes across a cancelled call.
async fn read_signal(
    reader: &mut CallSignalReader,
    session: &mut LiveAudioSession<HubAudioAuthority>,
) -> Result<CallSignal, CallSignalError> {
    match session.control_mut() {
        Some(control) => reader.read(control).await,
        None => Err(CallSignalError::Finished),
    }
}

/// After a final signal: finishes this side and waits a moment for the
/// reader to close the connection, so the signal is not lost to the close.
async fn finish_ring(session: &mut LiveAudioSession<HubAudioAuthority>) {
    if let Some(control) = session.control_mut() {
        let _ = control.finish_request();
    }
    let _ = timeout(RING_CLOSE_TIMEOUT, session.connection().closed()).await;
}

fn close(session: &LiveAudioSession<HubAudioAuthority>) {
    session
        .connection()
        .close(VarInt::from_u32(RING_CLOSE_CODE), b"dm call ring ended");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_signal_kind_is_reported_once() {
        let mut gate = SignalGate::default();
        assert!(gate.admit(CallSignal::Ringing));
        assert!(!gate.admit(CallSignal::Ringing));
        for signal in [
            CallSignal::Busy,
            CallSignal::Accept,
            CallSignal::Decline,
            CallSignal::Connect,
            CallSignal::Cancel,
            CallSignal::AnsweredElsewhere,
        ] {
            assert!(gate.admit(signal));
            assert!(!gate.admit(signal));
        }
    }
}

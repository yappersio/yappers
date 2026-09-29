//! Authenticated live-audio sessions over a dedicated Iroh ALPN.

mod handshake;
mod protocol;
mod ring;

pub use handshake::{
    AudioHandshakeAttempt, AudioHandshakeError, AudioHandshakeReplayCache,
    AudioSessionInitiatorAuth, AudioSessionResponderAuth, PreparedAudioResponder,
};
pub use hub_core::audio_session::{
    AudioSessionHello, AudioSessionHelloTranscript, AudioSessionParameters, AudioSessionProof,
    AudioSessionRole, AudioSessionTranscript,
};
pub use hub_crypto::{AUDIO_SESSION_EXPORTER_LABEL, AudioSessionExporterSecret};
pub use protocol::{
    LiveAudioClient, LiveAudioConnectError, LiveAudioProtocolHandler, LiveAudioResponderService,
    LiveAudioSession,
};
pub use ring::{
    CALL_SIGNAL_WRITE_TIMEOUT, CallSignal, CallSignalError, read_call_signal, write_call_signal,
};

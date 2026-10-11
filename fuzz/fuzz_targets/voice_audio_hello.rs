#![no_main]
mod bounded;
use hub_core::{
    audio::AudioAccept,
    audio_session::{
        AudioReceiverReport, AudioSessionDeny, AudioSessionHello, AudioSessionHelloTranscript,
        AudioSessionProof, AudioSessionProofUnsigned, AudioSessionReady, AudioSessionTranscript,
    },
    voice_link::{
        SignedVoiceLinkProof, VoiceLinkFrame, VoiceLinkHello, VoiceLinkProofUnsigned,
        VoiceLinkReady, VoiceLinkTranscript,
    },
};
// The live-audio handshake (hub-net `live_audio::handshake`, `read_wire_body`) and the
// voice-link handshake (hub-net `voice_link::link::read_message`, which falls back to a
// `VoiceLinkFrame` close or unknown control) read these bodies from a peer before any proof
// is checked; the decrypted `AudioAccept` follows an admitted offer (hub-app admission).
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<VoiceLinkHello>(bytes);
    bounded::body::<VoiceLinkTranscript>(bytes);
    bounded::body::<VoiceLinkProofUnsigned>(bytes);
    bounded::body::<SignedVoiceLinkProof>(bytes);
    bounded::body::<VoiceLinkReady>(bytes);
    bounded::body::<VoiceLinkFrame>(bytes);
    bounded::body::<AudioSessionHello>(bytes);
    bounded::body::<AudioSessionHelloTranscript>(bytes);
    bounded::body::<AudioSessionTranscript>(bytes);
    bounded::body::<AudioSessionProofUnsigned>(bytes);
    bounded::body::<AudioSessionProof>(bytes);
    bounded::body::<AudioSessionReady>(bytes);
    bounded::body::<AudioSessionDeny>(bytes);
    bounded::body::<AudioReceiverReport>(bytes);
    bounded::body::<AudioAccept>(bytes);
}));

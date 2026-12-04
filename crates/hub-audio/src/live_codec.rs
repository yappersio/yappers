use ropus::{Application, Bitrate, Channels, Encoder, FrameDuration, InbandFec, Signal};

use crate::{
    EncoderSettings, FRAME_SAMPLES_PER_CHANNEL, MAX_BITRATE_BPS, MAX_MEDIA_PAYLOAD_BYTES,
    MIN_BITRATE_BPS, SAMPLE_RATE_HZ,
};

/// Longest packet the encoder emits for a frame it leaves to discontinuous
/// transmission: such a packet carries no audio and is never sent.
pub(crate) const DTX_PACKET_MAX_BYTES: usize = 2;
const ACTIVITY_ANALYSIS_COMPLEXITY: u8 = 10;

/// Opus voice encoder with discontinuous transmission on: after 200 ms of
/// silence it emits packets of at most [`DTX_PACKET_MAX_BYTES`] that need not
/// be sent, with a real comfort-noise frame every 400 ms.
///
/// It runs at complexity 10, the level at which Opus's signal analysis
/// decides activity: only silence or noise far below the speech peak is left
/// out, never a steady voiced sound, which the plain SILK voice detector
/// would take for background noise. A voice session encodes once for all its
/// links, so the analysis is paid once.
pub struct LiveEncoder {
    encoder: Encoder,
    settings: EncoderSettings,
}

impl LiveEncoder {
    pub fn new(settings: EncoderSettings) -> Result<Self, LiveCodecError> {
        validate_settings(settings)?;
        let encoder = Encoder::builder(SAMPLE_RATE_HZ, Channels::Mono, Application::Voip)
            .frame_duration(FrameDuration::Ms20)
            .bitrate(Bitrate::Bits(settings.bitrate_bps))
            .signal(Signal::Voice)
            .complexity(ACTIVITY_ANALYSIS_COMPLEXITY)
            .vbr(true)
            .vbr_constraint(true)
            .packet_loss_perc(settings.packet_loss_percent)
            .inband_fec(fec_mode(settings.fec))
            .dtx(true)
            .build()
            .map_err(|_| LiveCodecError::Setup)?;
        Ok(Self { encoder, settings })
    }

    #[must_use]
    pub const fn settings(&self) -> EncoderSettings {
        self.settings
    }

    pub fn apply_settings(&mut self, settings: EncoderSettings) -> Result<(), LiveCodecError> {
        validate_settings(settings)?;
        self.encoder
            .set_bitrate(Bitrate::Bits(settings.bitrate_bps))
            .map_err(|_| LiveCodecError::Settings)?;
        self.encoder
            .set_packet_loss_perc(settings.packet_loss_percent)
            .map_err(|_| LiveCodecError::Settings)?;
        self.encoder
            .set_inband_fec(fec_mode(settings.fec))
            .map_err(|_| LiveCodecError::Settings)?;
        self.settings = settings;
        Ok(())
    }

    pub fn encode(&mut self, pcm: &[i16]) -> Result<Vec<u8>, LiveCodecError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(LiveCodecError::PcmFrameSize);
        }
        let mut packet = [0_u8; MAX_MEDIA_PAYLOAD_BYTES];
        let encoded = self
            .encoder
            .encode(pcm, &mut packet)
            .map_err(|_| LiveCodecError::Encode)?;
        if encoded == 0 || encoded > MAX_MEDIA_PAYLOAD_BYTES {
            return Err(LiveCodecError::PacketSize);
        }
        Ok(packet[..encoded].to_vec())
    }
}

fn validate_settings(settings: EncoderSettings) -> Result<(), LiveCodecError> {
    if !(MIN_BITRATE_BPS..=MAX_BITRATE_BPS).contains(&settings.bitrate_bps)
        || settings.packet_loss_percent > 30
    {
        return Err(LiveCodecError::Settings);
    }
    Ok(())
}

const fn fec_mode(enabled: bool) -> InbandFec {
    if enabled {
        InbandFec::Enabled
    } else {
        InbandFec::Disabled
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LiveCodecError {
    #[error("live Opus codec setup failed")]
    Setup,
    #[error("live Opus encoder settings are invalid")]
    Settings,
    #[error("live PCM frame must hold exactly one 20 ms frame")]
    PcmFrameSize,
    #[error("live Opus encode failed")]
    Encode,
    #[error("live Opus packet size is invalid")]
    PacketSize,
}

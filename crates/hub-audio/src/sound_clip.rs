//! Soundboard clips: bounded Ogg Opus encode/decode, trimming, fades and
//! loudness normalisation (2026-11-18 design, sections 4.1 to 4.3).
//!
//! The clip path is deliberately separate from the live voice codec: clips
//! are decoded once into 20 ms frames and played from memory, and every
//! upload is decoded and re-encoded rather than stored or forwarded as it
//! arrived. Only Ogg Opus and PCM16 WAV are accepted until the coordinator
//! approves a wider decoder.

use audioadapter_buffers::direct::InterleavedSlice;
use ropus::{Application, Bitrate, Channels, DecodeMode, Decoder, Encoder, FrameDuration, Signal};
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use crate::{FRAME_SAMPLES_PER_CHANNEL, MAX_MEDIA_PAYLOAD_BYTES, SAMPLE_RATE_HZ};

/// Shortest clip the soundboard accepts.
pub const SOUND_CLIP_MIN_MS: u16 = 100;
/// Longest clip the soundboard accepts: 8 s (a clip saved under the earlier 5 s stays valid).
pub const SOUND_CLIP_MAX_MS: u16 = 8_000;
/// Largest encoded clip the soundboard accepts. At [`SOUND_CLIP_BITRATE_BPS`] the longest clip
/// is about 48 KB of Opus plus its Ogg pages, so 256 KiB leaves more than five times the room.
pub const SOUND_CLIP_MAX_BYTES: usize = 262_144;
/// Bitrate every clip is encoded at.
pub const SOUND_CLIP_BITRATE_BPS: u32 = 48_000;
/// Loudness every clip is normalised to.
pub const SOUND_CLIP_TARGET_LUFS: f32 = -16.0;
/// True-peak ceiling every clip is normalised under.
pub const SOUND_CLIP_TRUE_PEAK_DBTP: f32 = -1.5;
/// Fade applied at both ends of a clip.
pub const SOUND_CLIP_FADE_MS: u16 = 5;
/// The Ogg page serial every clip writer uses: clips are content-addressed
/// and need no random stream id.
const CLIP_OGG_SERIAL: u32 = 0x534e_4442;
/// Ogg page header bytes before its segment table.
const OGG_PAGE_HEADER_BYTES: usize = 27;

/// A prepared clip: 20 ms frames of 48 kHz mono PCM and its real content
/// length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundClip {
    frames: Vec<[i16; FRAME_SAMPLES_PER_CHANNEL]>,
    duration_ms: u16,
}

impl SoundClip {
    /// Wraps already prepared frames. `duration_ms` is the real content
    /// length, never the padded one.
    pub fn from_frames(
        frames: Vec<[i16; FRAME_SAMPLES_PER_CHANNEL]>,
        duration_ms: u16,
    ) -> Result<Self, SoundClipError> {
        if !(SOUND_CLIP_MIN_MS..=SOUND_CLIP_MAX_MS).contains(&duration_ms) {
            return Err(SoundClipError::Duration);
        }
        if frames.is_empty() {
            return Err(SoundClipError::Empty);
        }
        Ok(Self {
            frames,
            duration_ms,
        })
    }

    #[must_use]
    pub fn frames(&self) -> &[[i16; FRAME_SAMPLES_PER_CHANNEL]] {
        &self.frames
    }

    #[must_use]
    pub const fn duration_ms(&self) -> u16 {
        self.duration_ms
    }

    /// The frame that holds sample `position`, `None` past the end.
    #[must_use]
    pub fn frame_at(&self, position: usize) -> Option<&[i16; FRAME_SAMPLES_PER_CHANNEL]> {
        self.frames.get(position)
    }
}

/// One upload's trim window, in milliseconds into the decoded source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundClipTrim {
    pub start_ms: u16,
    pub end_ms: u16,
}

impl SoundClipTrim {
    #[must_use]
    pub const fn new(start_ms: u16, end_ms: u16) -> Self {
        Self { start_ms, end_ms }
    }

    fn validate(self) -> Result<(), SoundClipError> {
        if self.end_ms <= self.start_ms
            || self.end_ms - self.start_ms > SOUND_CLIP_MAX_MS
            || self.end_ms - self.start_ms < SOUND_CLIP_MIN_MS
        {
            return Err(SoundClipError::Duration);
        }
        Ok(())
    }
}

/// A measured clip: its integrated loudness and the one gain applied.
#[derive(Clone, Debug, PartialEq)]
pub struct NormalisedClip {
    pub clip: SoundClip,
    /// Integrated loudness of the prepared input, before gain.
    pub measured_lufs: f32,
    /// The single linear gain applied, in decibels.
    pub applied_gain_db: f32,
}

/// Reads a source file, trims it, downmixes and resamples it to 48 kHz mono,
/// applies the 20 Hz high-pass and fades, then normalises it to
/// [`SOUND_CLIP_TARGET_LUFS`] under [`SOUND_CLIP_TRUE_PEAK_DBTP`].
pub fn prepare_sound_clip(
    source: &[u8],
    trim: SoundClipTrim,
) -> Result<NormalisedClip, SoundClipError> {
    trim.validate()?;
    let (pcm, channels, source_rate_hz) = decode_source(source)?;
    let mut mono = downmix(&pcm, channels)?;
    mono = resample_to_48k(&mono, source_rate_hz)?;
    let start = usize::from(trim.start_ms) * SAMPLE_RATE_HZ as usize / 1_000;
    let end = usize::from(trim.end_ms) * SAMPLE_RATE_HZ as usize / 1_000;
    if end > mono.len() {
        return Err(SoundClipError::Duration);
    }
    let mut pcm = mono[start..end].to_vec();
    high_pass_20hz(&mut pcm);
    apply_fades(&mut pcm);
    let duration_ms = u16::try_from(pcm.len() / (SAMPLE_RATE_HZ as usize / 1_000))
        .map_err(|_| SoundClipError::Duration)?;
    normalise(pcm, duration_ms)
}

/// Measures and normalises 48 kHz mono PCM already trimmed to its content
/// length.
pub fn normalise(pcm: Vec<i16>, duration_ms: u16) -> Result<NormalisedClip, SoundClipError> {
    if !(SOUND_CLIP_MIN_MS..=SOUND_CLIP_MAX_MS).contains(&duration_ms) {
        return Err(SoundClipError::Duration);
    }
    let measured = measure_lufs(&pcm);
    if !measured.is_finite() {
        return Err(SoundClipError::Silent);
    }
    let peak = true_peak_dbfs(&pcm);
    let wanted = SOUND_CLIP_TARGET_LUFS - measured;
    let allowed = SOUND_CLIP_TRUE_PEAK_DBTP - peak;
    let gain_db = wanted.min(allowed);
    let gain = 10_f32.powf(gain_db / 20.0);
    let scaled: Vec<i16> = pcm
        .into_iter()
        .map(|sample| (f32::from(sample) * gain).round().clamp(-32768.0, 32767.0) as i16)
        .collect();
    let frames = to_frames(&scaled, duration_ms)?;
    Ok(NormalisedClip {
        clip: SoundClip::from_frames(frames, duration_ms)?,
        measured_lufs: measured,
        applied_gain_db: gain_db,
    })
}

/// Encodes a prepared clip as one Ogg Opus logical stream at 48 kbps.
pub fn encode_sound_clip(clip: &SoundClip) -> Result<Vec<u8>, SoundClipError> {
    let mut encoder = Encoder::builder(SAMPLE_RATE_HZ, Channels::Mono, Application::Audio)
        .frame_duration(FrameDuration::Ms20)
        .bitrate(Bitrate::Bits(SOUND_CLIP_BITRATE_BPS))
        .signal(Signal::Music)
        .complexity(10)
        .vbr(true)
        .vbr_constraint(true)
        .inband_fec(ropus::InbandFec::Disabled)
        .dtx(false)
        .build()
        .map_err(|_| SoundClipError::Encode)?;
    let pre_skip = u16::try_from(encoder.lookahead()).map_err(|_| SoundClipError::Encode)?;
    let head = opus_head(pre_skip);
    let tags = opus_tags();
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut packet = [0_u8; MAX_MEDIA_PAYLOAD_BYTES];
    for frame in clip.frames() {
        let written = encoder
            .encode(frame, &mut packet)
            .map_err(|_| SoundClipError::Encode)?;
        if written == 0 || written > MAX_MEDIA_PAYLOAD_BYTES {
            return Err(SoundClipError::Encode);
        }
        packets.push(packet[..written].to_vec());
    }
    // One silent frame flushes the encoder's look-ahead, so a decoder sees
    // every content sample after it drops the pre-skip.
    let silence = [0_i16; FRAME_SAMPLES_PER_CHANNEL];
    let written = encoder
        .encode(&silence, &mut packet)
        .map_err(|_| SoundClipError::Encode)?;
    if written == 0 || written > MAX_MEDIA_PAYLOAD_BYTES {
        return Err(SoundClipError::Encode);
    }
    packets.push(packet[..written].to_vec());
    let content_samples = usize::from(clip.duration_ms()) * SAMPLE_RATE_HZ as usize / 1_000;
    let ogg = mux_ogg(
        CLIP_OGG_SERIAL,
        &head,
        &tags,
        &packets,
        pre_skip,
        content_samples,
    )?;
    if ogg.len() > SOUND_CLIP_MAX_BYTES {
        return Err(SoundClipError::TooLarge);
    }
    Ok(ogg)
}

/// Decodes one Ogg Opus clip written by [`encode_sound_clip`] or any player
/// that follows RFC 7845's OpusHead/OpusTags layout.
pub fn decode_sound_clip(bytes: &[u8]) -> Result<SoundClip, SoundClipError> {
    if bytes.len() > SOUND_CLIP_MAX_BYTES {
        return Err(SoundClipError::TooLarge);
    }
    let (head, packets, final_granule, serial) = demux_ogg(bytes)?;
    if serial != CLIP_OGG_SERIAL {
        return Err(SoundClipError::Corrupt);
    }
    let pre_skip = parse_opus_head(&head)?;
    if packets.is_empty() {
        return Err(SoundClipError::Corrupt);
    }
    parse_opus_tags(&packets[0])?;
    // The granule position gives the real duration before one packet is
    // decoded, so an over-long stream costs no PCM buffer.
    let content =
        usize::try_from(final_granule.saturating_sub(u64::from(pre_skip))).unwrap_or(usize::MAX);
    if content > usize::from(SOUND_CLIP_MAX_MS) * SAMPLE_RATE_HZ as usize / 1_000 {
        return Err(SoundClipError::Duration);
    }
    // This decoder takes only 20 ms packets; anything past the longest
    // clip's count is malformed before its audio is decoded.
    let max_audio_packets = usize::from(SOUND_CLIP_MAX_MS) / 20 + 1;
    if packets.len() - 1 > max_audio_packets {
        return Err(SoundClipError::Corrupt);
    }
    let mut decoder =
        Decoder::new(SAMPLE_RATE_HZ, Channels::Mono).map_err(|_| SoundClipError::Decode)?;
    let mut pcm: Vec<i16> = Vec::new();
    let mut frame = vec![0_i16; FRAME_SAMPLES_PER_CHANNEL];
    for packet in &packets[1..] {
        let decoded = decoder
            .decode(packet, &mut frame, DecodeMode::Normal)
            .map_err(|_| SoundClipError::Decode)?;
        if decoded != FRAME_SAMPLES_PER_CHANNEL {
            return Err(SoundClipError::Decode);
        }
        pcm.extend_from_slice(&frame);
    }
    let skip = usize::from(pre_skip).min(pcm.len());
    let mut pcm = pcm.split_off(skip);
    // The final packet is padded with silence to a whole frame; the granule
    // position says where the real content ends.
    if content > 0 && content < pcm.len() {
        pcm.truncate(content);
    }
    if pcm.is_empty() {
        return Err(SoundClipError::Corrupt);
    }
    let duration_ms = u16::try_from(pcm.len() / (SAMPLE_RATE_HZ as usize / 1_000))
        .map_err(|_| SoundClipError::Duration)?;
    let frames = to_frames(&pcm, duration_ms)?;
    SoundClip::from_frames(frames, duration_ms)
}

/// The OpusHead pre-skip of an Ogg Opus clip, without decoding its audio.
#[cfg(test)]
pub fn ogg_opus_pre_skip(bytes: &[u8]) -> Result<u16, SoundClipError> {
    let (head, _, _, serial) = demux_ogg(bytes)?;
    if serial != CLIP_OGG_SERIAL {
        return Err(SoundClipError::Corrupt);
    }
    parse_opus_head(&head)
}

/// Longest source file [`prepare_sound_clip`] accepts, matching the host's
/// 32 MiB cap.
pub const SOUND_CLIP_MAX_SOURCE_BYTES: usize = 33_554_432;

fn opus_head(pre_skip: u16) -> Vec<u8> {
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(1);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
    head.extend_from_slice(&0_i16.to_le_bytes());
    head.push(0);
    head
}

fn opus_tags() -> Vec<u8> {
    let mut tags = Vec::with_capacity(16);
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&0_u32.to_le_bytes());
    tags.extend_from_slice(&0_u32.to_le_bytes());
    tags
}

fn parse_opus_head(head: &[u8]) -> Result<u16, SoundClipError> {
    if head.len() != 19 || &head[..8] != b"OpusHead" || head[8] != 1 || head[9] != 1 {
        return Err(SoundClipError::Corrupt);
    }
    let pre_skip = u16::from_le_bytes([head[10], head[11]]);
    let input_rate = u32::from_le_bytes([head[12], head[13], head[14], head[15]]);
    let gain = i16::from_le_bytes([head[16], head[17]]);
    if input_rate != SAMPLE_RATE_HZ || gain != 0 || head[18] != 0 {
        return Err(SoundClipError::Corrupt);
    }
    Ok(pre_skip)
}

/// One upload's Opus head fields: the pre-skip and its channel count, which
/// may be one or two. The input-rate and gain fields are informational; the
/// decoder always produces 48 kHz, and normalisation replaces the gain.
struct UploadHead {
    pre_skip: u16,
    channels: usize,
}

fn parse_upload_head(head: &[u8]) -> Result<UploadHead, SoundClipError> {
    if head.len() != 19
        || &head[..8] != b"OpusHead"
        || head[8] != 1
        || head[18] != 0
        || !(1..=2).contains(&head[9])
    {
        return Err(SoundClipError::Corrupt);
    }
    Ok(UploadHead {
        pre_skip: u16::from_le_bytes([head[10], head[11]]),
        channels: usize::from(head[9]),
    })
}

fn parse_opus_tags(tags: &[u8]) -> Result<(), SoundClipError> {
    parse_opus_tags_with(tags, true)
}

/// An upload's tags: any vendor string and comments, including a picture,
/// are read through and dropped. A malformed length is still corrupt.
fn parse_upload_tags(tags: &[u8]) -> Result<(), SoundClipError> {
    parse_opus_tags_with(tags, false)
}

fn parse_opus_tags_with(tags: &[u8], strict: bool) -> Result<(), SoundClipError> {
    if tags.len() < 16 || &tags[..8] != b"OpusTags" {
        return Err(SoundClipError::Corrupt);
    }
    let vendor = u32::from_le_bytes([tags[8], tags[9], tags[10], tags[11]]) as usize;
    let mut at = 12_usize
        .checked_add(vendor)
        .ok_or(SoundClipError::Corrupt)?;
    if tags.len() < at + 4 {
        return Err(SoundClipError::Corrupt);
    }
    let count = u32::from_le_bytes([tags[at], tags[at + 1], tags[at + 2], tags[at + 3]]);
    at += 4;
    if strict && count != 0 {
        return Err(SoundClipError::Corrupt);
    }
    for _ in 0..count {
        if tags.len() < at + 4 {
            return Err(SoundClipError::Corrupt);
        }
        let length =
            u32::from_le_bytes([tags[at], tags[at + 1], tags[at + 2], tags[at + 3]]) as usize;
        at = at.checked_add(4 + length).ok_or(SoundClipError::Corrupt)?;
        if at > tags.len() {
            return Err(SoundClipError::Corrupt);
        }
    }
    if at != tags.len() {
        return Err(SoundClipError::Corrupt);
    }
    Ok(())
}

fn mux_ogg(
    serial: u32,
    head: &[u8],
    tags: &[u8],
    packets: &[Vec<u8>],
    pre_skip: u16,
    content_samples: usize,
) -> Result<Vec<u8>, SoundClipError> {
    let mut ogg = Vec::new();
    let mut sequence = 0_u32;
    ogg.extend_from_slice(&ogg_page(0x02, 0, serial, sequence, &[head])?);
    sequence += 1;
    ogg.extend_from_slice(&ogg_page(0, 0, serial, sequence, &[tags])?);
    sequence += 1;
    let mut granule = 0_u64;
    for (index, group) in packets.chunks(32).enumerate() {
        let last = index + 1 == packets.len().div_ceil(32);
        let mut page: Vec<&[u8]> = Vec::with_capacity(group.len());
        for packet in group {
            page.push(packet);
        }
        granule = granule.saturating_add((group.len() as u64) * FRAME_SAMPLES_PER_CHANNEL as u64);
        if last {
            granule = content_samples as u64 + u64::from(pre_skip);
        }
        let flags = if last { 0x04 } else { 0 };
        ogg.extend_from_slice(&ogg_page(flags, granule, serial, sequence, &page)?);
        sequence += 1;
    }
    Ok(ogg)
}

fn ogg_page(
    header_type: u8,
    granule: u64,
    serial: u32,
    sequence: u32,
    packets: &[&[u8]],
) -> Result<Vec<u8>, SoundClipError> {
    let mut segments = Vec::new();
    let mut payload = Vec::new();
    for packet in packets {
        let mut left = packet.len();
        while left >= 255 {
            segments.push(255_u8);
            left -= 255;
        }
        segments.push(u8::try_from(left).map_err(|_| SoundClipError::Encode)?);
        payload.extend_from_slice(packet);
    }
    if segments.len() > 255 {
        return Err(SoundClipError::Encode);
    }
    let mut page = Vec::with_capacity(OGG_PAGE_HEADER_BYTES + segments.len() + payload.len());
    page.extend_from_slice(b"OggS");
    page.push(0);
    page.push(header_type);
    page.extend_from_slice(&granule.to_le_bytes());
    page.extend_from_slice(&serial.to_le_bytes());
    page.extend_from_slice(&sequence.to_le_bytes());
    page.extend_from_slice(&0_u32.to_le_bytes());
    page.push(segments.len() as u8);
    page.extend_from_slice(&segments);
    page.extend_from_slice(&payload);
    let crc = ogg_crc(&page);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    Ok(page)
}

/// One demuxed Ogg Opus stream: its OpusHead, its packets after the head,
/// its final granule position, and the one serial every page named.
type OggStream = (Vec<u8>, Vec<Vec<u8>>, u64, u32);

fn demux_ogg(bytes: &[u8]) -> Result<OggStream, SoundClipError> {
    let mut at = 0;
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut continuation = false;
    let mut seen_eos = false;
    let mut final_granule = 0_u64;
    let mut stream_serial: Option<u32> = None;
    while at < bytes.len() {
        if bytes.len() - at < OGG_PAGE_HEADER_BYTES || &bytes[at..at + 4] != b"OggS" {
            return Err(SoundClipError::Corrupt);
        }
        if bytes[at + 4] != 0 {
            return Err(SoundClipError::Corrupt);
        }
        let header_type = bytes[at + 5];
        let granule = u64::from_le_bytes(
            bytes[at + 6..at + 14]
                .try_into()
                .map_err(|_| SoundClipError::Corrupt)?,
        );
        let serial = u32::from_le_bytes(
            bytes[at + 14..at + 18]
                .try_into()
                .map_err(|_| SoundClipError::Corrupt)?,
        );
        let stored_crc = u32::from_le_bytes(
            bytes[at + 22..at + 26]
                .try_into()
                .map_err(|_| SoundClipError::Corrupt)?,
        );
        let segment_count = usize::from(bytes[at + 26]);
        let table_at = at + OGG_PAGE_HEADER_BYTES;
        if bytes.len() < table_at + segment_count {
            return Err(SoundClipError::Corrupt);
        }
        let table = &bytes[table_at..table_at + segment_count];
        let payload_len: usize = table.iter().map(|value| usize::from(*value)).sum();
        let payload_at = table_at + segment_count;
        if bytes.len() < payload_at + payload_len {
            return Err(SoundClipError::Corrupt);
        }
        let mut check = bytes[at..payload_at + payload_len].to_vec();
        check[22..26].fill(0);
        if ogg_crc(&check) != stored_crc || stream_serial.is_some_and(|known| known != serial) {
            return Err(SoundClipError::Corrupt);
        }
        stream_serial.get_or_insert(serial);
        if header_type & 0x01 != 0 && !continuation {
            return Err(SoundClipError::Corrupt);
        }
        let mut payload_at = payload_at;
        for value in table {
            let value = usize::from(*value);
            current.extend_from_slice(&bytes[payload_at..payload_at + value]);
            payload_at += value;
            if value < 255 {
                packets.push(std::mem::take(&mut current));
            }
        }
        continuation = table.last().is_some_and(|value| *value == 255);
        if header_type & 0x04 != 0 {
            seen_eos = true;
            final_granule = granule;
        }
        at = payload_at;
    }
    if !seen_eos || !current.is_empty() || packets.is_empty() {
        return Err(SoundClipError::Corrupt);
    }
    let head = packets.remove(0);
    let serial = stream_serial.ok_or(SoundClipError::Corrupt)?;
    Ok((head, packets, final_granule, serial))
}

fn decode_source(bytes: &[u8]) -> Result<(Vec<i16>, usize, u32), SoundClipError> {
    if bytes.len() > SOUND_CLIP_MAX_SOURCE_BYTES {
        return Err(SoundClipError::TooLarge);
    }
    if bytes.starts_with(b"OggS") {
        return decode_ogg_source(bytes);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        return decode_wav_pcm16(bytes);
    }
    Err(SoundClipError::SourceFormat)
}

/// Decodes an uploaded Ogg Opus file: any one serial, one or two channels,
/// any input-rate field, standard Opus frame durations and any tags. Stored
/// clips still take the strict [`decode_sound_clip`] path.
fn decode_ogg_source(bytes: &[u8]) -> Result<(Vec<i16>, usize, u32), SoundClipError> {
    let (head, packets, final_granule, _serial) = demux_ogg(bytes)?;
    let head = parse_upload_head(&head)?;
    if packets.is_empty() {
        return Err(SoundClipError::Corrupt);
    }
    parse_upload_tags(&packets[0])?;
    let content = final_granule.saturating_sub(u64::from(head.pre_skip));
    let content = usize::try_from(content).map_err(|_| SoundClipError::Duration)?;
    if content == 0 || content > usize::from(SOUND_CLIP_MAX_MS) * SAMPLE_RATE_HZ as usize / 1_000 {
        return Err(SoundClipError::Duration);
    }
    // The shortest standard Opus frame is 2.5 ms; more packets than the
    // longest clip can hold is malformed before its audio is decoded.
    let max_audio_packets = usize::from(SOUND_CLIP_MAX_MS) * 2 / 5 + 1;
    if packets.len() - 1 > max_audio_packets {
        return Err(SoundClipError::Corrupt);
    }
    let channels = head.channels;
    let mut decoder = Decoder::new(
        SAMPLE_RATE_HZ,
        if channels == 1 {
            Channels::Mono
        } else {
            Channels::Stereo
        },
    )
    .map_err(|_| SoundClipError::Decode)?;
    let mut frame = vec![0_i16; 5_760 * channels];
    let mut pcm: Vec<i16> = Vec::with_capacity(content * channels);
    for packet in &packets[1..] {
        let frames = decoder
            .decode(packet, &mut frame, DecodeMode::Normal)
            .map_err(|_| SoundClipError::Decode)?;
        if !matches!(frames, 120 | 240 | 480 | 960 | 1_920 | 2_880) {
            return Err(SoundClipError::Decode);
        }
        pcm.extend_from_slice(&frame[..frames * channels]);
    }
    let skip = usize::from(head.pre_skip) * channels;
    if skip > pcm.len() {
        return Err(SoundClipError::Corrupt);
    }
    let mut pcm = pcm.split_off(skip);
    pcm.truncate(content * channels);
    if pcm.is_empty() {
        return Err(SoundClipError::Corrupt);
    }
    Ok((pcm, channels, SAMPLE_RATE_HZ))
}

fn decode_wav_pcm16(bytes: &[u8]) -> Result<(Vec<i16>, usize, u32), SoundClipError> {
    let mut at = 12_usize;
    let mut channels = 0_usize;
    let mut sample_rate = 0_u32;
    let mut bits = 0_u16;
    let mut format = 0_u16;
    let mut data: Option<&[u8]> = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(
            bytes[at + 4..at + 8]
                .try_into()
                .map_err(|_| SoundClipError::Corrupt)?,
        ) as usize;
        at += 8;
        if at + len > bytes.len() {
            return Err(SoundClipError::Corrupt);
        }
        let body = &bytes[at..at + len];
        match id {
            b"fmt " => {
                if len < 16 {
                    return Err(SoundClipError::Corrupt);
                }
                format = u16::from_le_bytes([body[0], body[1]]);
                channels = usize::from(u16::from_le_bytes([body[2], body[3]]));
                sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                bits = u16::from_le_bytes([body[14], body[15]]);
            }
            b"data" => data = Some(body),
            _ => {}
        }
        at += len + (len & 1);
    }
    if format != 1 || bits != 16 || !(1..=2).contains(&channels) || sample_rate == 0 {
        return Err(SoundClipError::SourceFormat);
    }
    let data = data.ok_or(SoundClipError::Corrupt)?;
    if data.len() % (2 * channels) != 0 {
        return Err(SoundClipError::Corrupt);
    }
    let frames = data.len() / (2 * channels);
    let duration_ms = (frames as u64) * 1_000 / u64::from(sample_rate);
    if duration_ms > u64::from(SOUND_CLIP_MAX_MS) {
        return Err(SoundClipError::Duration);
    }
    let pcm = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    Ok((pcm, channels, sample_rate))
}

fn downmix(pcm: &[i16], channels: usize) -> Result<Vec<i16>, SoundClipError> {
    match channels {
        1 => Ok(pcm.to_vec()),
        2 => Ok(pcm
            .chunks_exact(2)
            .map(|pair| {
                let sum = i32::from(pair[0]) + i32::from(pair[1]);
                i16::try_from(sum / 2).unwrap_or_default()
            })
            .collect()),
        _ => Err(SoundClipError::SourceFormat),
    }
}

/// Band-limited resampling to 48 kHz. An exact 48 kHz source is already in
/// the fmt the clip pipeline uses and is copied unchanged.
fn resample_to_48k(pcm: &[i16], from_hz: u32) -> Result<Vec<i16>, SoundClipError> {
    if from_hz == SAMPLE_RATE_HZ {
        return Ok(pcm.to_vec());
    }
    let max_out = usize::from(SOUND_CLIP_MAX_MS) * SAMPLE_RATE_HZ as usize / 1_000;
    Ok(resample_float(pcm, from_hz, SAMPLE_RATE_HZ)?
        .into_iter()
        .take(max_out)
        .map(|sample| (sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
        .collect())
}

/// Rubato sinc interpolation between two rates, in normalised floats.
fn resample_float(pcm: &[i16], from_hz: u32, to_hz: u32) -> Result<Vec<f32>, SoundClipError> {
    if pcm.is_empty() || from_hz == 0 || to_hz == 0 {
        return Err(SoundClipError::SourceFormat);
    }
    let input: Vec<f32> = pcm
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect();
    let parameters = SincInterpolationParameters::new(128, WindowFunction::Blackman2)
        .interpolation(SincInterpolationType::Cubic)
        .oversampling_factor(128);
    let mut resampler = Async::<f32>::new_sinc(
        f64::from(to_hz) / f64::from(from_hz),
        1.02,
        &parameters,
        1_024,
        1,
        FixedAsync::Input,
    )
    .map_err(|_| SoundClipError::Resample)?;
    let input =
        InterleavedSlice::new(&input, 1, pcm.len()).map_err(|_| SoundClipError::Resample)?;
    let output = resampler
        .process_all(&input, pcm.len(), None)
        .map_err(|_| SoundClipError::Resample)?;
    Ok(output.take_data())
}

fn high_pass_20hz(pcm: &mut [i16]) {
    if pcm.is_empty() {
        return;
    }
    let q = std::f32::consts::FRAC_1_SQRT_2;
    let w0 = std::f32::consts::TAU * 20.0 / SAMPLE_RATE_HZ as f32;
    let cos = w0.cos();
    let alpha = w0.sin() / (2.0 * q);
    let a0 = 1.0 + alpha;
    let b0 = (1.0 + cos) / 2.0 / a0;
    let b1 = -(1.0 + cos) / a0;
    let b2 = (1.0 + cos) / 2.0 / a0;
    let a1 = -2.0 * cos / a0;
    let a2 = (1.0 - alpha) / a0;
    let mut x1 = 0.0_f32;
    let mut x2 = 0.0_f32;
    let mut y1 = 0.0_f32;
    let mut y2 = 0.0_f32;
    for sample in pcm {
        let x0 = f32::from(*sample);
        let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        *sample = y0.round().clamp(-32768.0, 32767.0) as i16;
    }
}

fn apply_fades(pcm: &mut [i16]) {
    let fade = usize::from(SOUND_CLIP_FADE_MS) * SAMPLE_RATE_HZ as usize / 1_000;
    if pcm.len() < fade * 2 || fade == 0 {
        return;
    }
    for index in 0..fade {
        let factor = index as f32 / fade as f32;
        pcm[index] = (f32::from(pcm[index]) * factor).round() as i16;
        let last = pcm.len() - 1 - index;
        pcm[last] = (f32::from(pcm[last]) * factor).round() as i16;
    }
}

fn to_frames(
    pcm: &[i16],
    duration_ms: u16,
) -> Result<Vec<[i16; FRAME_SAMPLES_PER_CHANNEL]>, SoundClipError> {
    let wanted = usize::from(duration_ms) * SAMPLE_RATE_HZ as usize / 1_000;
    let mut pcm = pcm.to_vec();
    if pcm.len() < wanted {
        pcm.resize(wanted, 0);
    }
    let mut frames = Vec::with_capacity(wanted.div_ceil(FRAME_SAMPLES_PER_CHANNEL));
    for chunk in pcm[..wanted].chunks(FRAME_SAMPLES_PER_CHANNEL) {
        let mut frame = [0_i16; FRAME_SAMPLES_PER_CHANNEL];
        frame[..chunk.len()].copy_from_slice(chunk);
        frames.push(frame);
    }
    Ok(frames)
}

/// BS.1770-4 integrated loudness of 48 kHz mono PCM.
fn measure_lufs(pcm: &[i16]) -> f32 {
    if pcm.is_empty() {
        return f32::NEG_INFINITY;
    }
    let weighted = k_weight(pcm);
    let block = SAMPLE_RATE_HZ as usize * 400 / 1_000;
    let hop = block / 4;
    let mut blocks: Vec<f64> = Vec::new();
    if weighted.len() < block {
        blocks.push(mean_square(&weighted));
    } else {
        let mut at = 0;
        while at + block <= weighted.len() {
            blocks.push(mean_square(&weighted[at..at + block]));
            at += hop;
        }
    }
    let absolute: Vec<f64> = blocks
        .into_iter()
        .filter(|energy| loudness_of(*energy) >= -70.0)
        .collect();
    if absolute.is_empty() {
        return f32::NEG_INFINITY;
    }
    let ungated = loudness_of(absolute.iter().sum::<f64>() / absolute.len() as f64);
    let relative = ungated - 10.0;
    let gated: Vec<f64> = absolute
        .into_iter()
        .filter(|energy| loudness_of(*energy) >= relative)
        .collect();
    if gated.is_empty() {
        return f32::NEG_INFINITY;
    }
    loudness_of(gated.iter().sum::<f64>() / gated.len() as f64)
}

fn loudness_of(mean_square: f64) -> f32 {
    if mean_square <= 0.0 {
        f32::NEG_INFINITY
    } else {
        (-0.691 + 10.0 * mean_square.log10()) as f32
    }
}

fn mean_square(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum::<f64>()
        / samples.len().max(1) as f64
}

fn k_weight(pcm: &[i16]) -> Vec<f32> {
    // BS.1770-4's two stages at 48 kHz, applied as two biquads.
    let mut values: Vec<f32> = pcm
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect();
    values = biquad(
        &values,
        [1.535_124_9, -2.691_696_2, 1.198_392_8],
        [1.0, -1.690_659_3, 0.732_480_77],
    );
    biquad(&values, [1.0, -2.0, 1.0], [1.0, -1.990_047_5, 0.990_072_25])
}

fn biquad(samples: &[f32], b: [f32; 3], a: [f32; 3]) -> Vec<f32> {
    let mut out = Vec::with_capacity(samples.len());
    let (mut x1, mut x2, mut y1, mut y2) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    for sample in samples {
        let x0 = *sample;
        let y0 = b[0] * x0 + b[1] * x1 + b[2] * x2 - a[1] * y1 - a[2] * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        out.push(y0);
    }
    out
}

/// True peak in dBFS: the sample peak beside a four-times oversampled
/// reconstruction, so an inter-sample crest above the samples is measured.
fn true_peak_dbfs(pcm: &[i16]) -> f32 {
    let sample_peak = pcm
        .iter()
        .map(|sample| f32::from(*sample).abs() / 32768.0)
        .fold(0.0_f32, f32::max);
    let oversampled_peak = resample_float(pcm, SAMPLE_RATE_HZ, SAMPLE_RATE_HZ * 4)
        .map(|values| {
            values
                .iter()
                .map(|sample| sample.abs())
                .fold(0.0_f32, f32::max)
        })
        .unwrap_or(sample_peak);
    let peak = sample_peak.max(oversampled_peak);
    if peak <= 0.0 {
        f32::NEG_INFINITY
    } else {
        20.0 * peak.log10()
    }
}

fn ogg_crc(bytes: &[u8]) -> u32 {
    let mut crc = 0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SoundClipError {
    #[error("sound clip duration is outside its bounds")]
    Duration,
    #[error("sound clip has no audio")]
    Empty,
    #[error("sound clip source format is not supported")]
    SourceFormat,
    #[error("sound clip is corrupt or truncated")]
    Corrupt,
    #[error("sound clip is silent")]
    Silent,
    #[error("sound clip encode failed")]
    Encode,
    #[error("sound clip decode failed")]
    Decode,
    #[error("sound clip resample failed")]
    Resample,
    #[error("sound clip is larger than its bound")]
    TooLarge,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(samples: usize, hz: f32, amplitude: f32) -> Vec<i16> {
        (0..samples)
            .map(|index| {
                let t = index as f32 / SAMPLE_RATE_HZ as f32;
                (f32::sin(t * hz * std::f32::consts::TAU) * amplitude * 32767.0) as i16
            })
            .collect()
    }

    fn wav_stereo(pcm: &[i16], rate: u32) -> Vec<u8> {
        wav(pcm, rate, 2)
    }

    fn wav_mono(pcm: &[i16], rate: u32) -> Vec<u8> {
        wav(pcm, rate, 1)
    }

    fn wav(pcm: &[i16], rate: u32, channels: u16) -> Vec<u8> {
        let data_len = u32::try_from(pcm.len() * 2).unwrap();
        let block_align = channels * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * u32::from(block_align)).to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for sample in pcm {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    #[test]
    fn a_clip_round_trips_through_ogg_opus_at_minimum_and_maximum_duration() {
        for duration in [SOUND_CLIP_MIN_MS, SOUND_CLIP_MAX_MS] {
            let samples = usize::from(duration) * 48;
            let prepared = normalise(tone(samples, 440.0, 0.2), duration).unwrap();
            let encoded = encode_sound_clip(&prepared.clip).unwrap();
            let decoded = decode_sound_clip(&encoded).unwrap();
            assert_eq!(decoded.duration_ms(), duration);
            assert!(
                decoded.frames().len() >= prepared.clip.frames().len(),
                "{duration} ms"
            );
            assert_eq!(ogg_opus_pre_skip(&encoded).unwrap(), 312);
        }
    }

    #[test]
    fn durations_outside_the_bounds_are_refused() {
        for duration in [0, SOUND_CLIP_MIN_MS - 1, SOUND_CLIP_MAX_MS + 1] {
            let result = normalise(tone(4_800, 440.0, 0.2), duration);
            assert!(result.is_err(), "{duration}");
        }
    }

    #[test]
    fn a_stereo_44k_source_downmixes_and_resamples_to_48k_mono() {
        let mut stereo = Vec::with_capacity(44_100);
        for index in 0..44_100 {
            let t = index as f32 / 44_100.0;
            let sample = (f32::sin(t * 440.0 * std::f32::consts::TAU) * 8_000.0) as i16;
            stereo.push(sample);
            stereo.push(sample);
        }
        let wav = wav_stereo(&stereo, 44_100);
        let prepared = prepare_sound_clip(&wav, SoundClipTrim::new(0, 500)).unwrap();
        assert_eq!(prepared.clip.duration_ms(), 500);
        assert_eq!(prepared.clip.frames().len(), 25);
    }

    #[test]
    fn normalisation_reaches_the_target_and_keeps_the_true_peak_ceiling() {
        let prepared = normalise(tone(48_000, 1_000.0, 0.1), 1_000).unwrap();
        let landed = prepared.measured_lufs + prepared.applied_gain_db;
        assert!((landed - SOUND_CLIP_TARGET_LUFS).abs() < 0.5, "{landed}");

        // A full-scale click cannot be pushed to -16 LUFS without breaking
        // the peak ceiling, so the gain stops at the ceiling instead.
        let mut click = vec![0_i16; 48_000];
        click[10_000] = 30_000;
        click[10_001] = -30_000;
        let prepared = normalise(click, 1_000).unwrap();
        assert!(
            true_peak_dbfs(
                &prepared
                    .clip
                    .frames()
                    .iter()
                    .flat_map(|frame| frame.iter().copied())
                    .collect::<Vec<_>>()
            ) <= SOUND_CLIP_TRUE_PEAK_DBTP + 0.1
        );
    }

    fn upload_head(pre_skip: u16, channels: u8, input_rate: u32) -> Vec<u8> {
        let mut head = b"OpusHead".to_vec();
        head.push(1);
        head.push(channels);
        head.extend_from_slice(&pre_skip.to_le_bytes());
        head.extend_from_slice(&input_rate.to_le_bytes());
        head.extend_from_slice(&0_i16.to_le_bytes());
        head.push(0);
        head
    }

    fn upload_tags(comments: &[&[u8]]) -> Vec<u8> {
        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&0_u32.to_le_bytes());
        tags.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for comment in comments {
            tags.extend_from_slice(&(comment.len() as u32).to_le_bytes());
            tags.extend_from_slice(comment);
        }
        tags
    }

    fn upload_ogg(
        serial: u32,
        channels: Channels,
        frame_ms: u16,
        duration_ms: u16,
        input_rate: u32,
        comments: &[&[u8]],
    ) -> Vec<u8> {
        let frame_duration = if frame_ms == 10 {
            FrameDuration::Ms10
        } else {
            FrameDuration::Ms20
        };
        let mut encoder = Encoder::builder(SAMPLE_RATE_HZ, channels, Application::Audio)
            .frame_duration(frame_duration)
            .bitrate(Bitrate::Bits(SOUND_CLIP_BITRATE_BPS))
            .signal(Signal::Music)
            .complexity(10)
            .vbr(true)
            .vbr_constraint(true)
            .build()
            .unwrap();
        let pre_skip = u16::try_from(encoder.lookahead()).unwrap();
        let frames_per_packet = usize::from(frame_ms) * SAMPLE_RATE_HZ as usize / 1_000;
        let channel_count = channels.count();
        let mut packets = Vec::new();
        for packet_index in 0..usize::from(duration_ms) / usize::from(frame_ms) {
            let mut frame = vec![0_i16; frames_per_packet * channel_count];
            for (index, sample) in frame.iter_mut().enumerate() {
                let at = (packet_index * frames_per_packet + index / channel_count) as f32
                    / SAMPLE_RATE_HZ as f32;
                *sample = (f32::sin(at * 440.0 * std::f32::consts::TAU) * 8_000.0) as i16;
            }
            let mut packet = [0_u8; MAX_MEDIA_PAYLOAD_BYTES];
            let written = encoder.encode(&frame, &mut packet).unwrap();
            packets.push(packet[..written].to_vec());
        }
        // One silent frame flushes the encoder's look-ahead, as a normal
        // encoder does; the granule then marks the real content length.
        let silence = vec![0_i16; frames_per_packet * channel_count];
        let mut packet = [0_u8; MAX_MEDIA_PAYLOAD_BYTES];
        let written = encoder.encode(&silence, &mut packet).unwrap();
        packets.push(packet[..written].to_vec());
        mux_ogg(
            serial,
            &upload_head(pre_skip, channel_count as u8, input_rate),
            &upload_tags(comments),
            &packets,
            pre_skip,
            usize::from(duration_ms) * SAMPLE_RATE_HZ as usize / 1_000,
        )
        .unwrap()
    }

    fn amplitude_at(pcm: &[i16], hz: f32) -> f32 {
        let mut real = 0.0_f32;
        let mut imaginary = 0.0_f32;
        for (index, sample) in pcm.iter().enumerate() {
            let phase = index as f32 * hz * std::f32::consts::TAU / SAMPLE_RATE_HZ as f32;
            real += f32::from(*sample) * phase.cos();
            imaginary += f32::from(*sample) * phase.sin();
        }
        2.0 * (real * real + imaginary * imaginary).sqrt() / pcm.len() as f32
    }

    #[test]
    fn a_wav_uses_its_header_rate() {
        let mut pcm = Vec::with_capacity(22_050);
        for index in 0..22_050 {
            let at = index as f32 / 44_100.0;
            pcm.push((f32::sin(at * 440.0 * std::f32::consts::TAU) * 8_000.0) as i16);
        }
        let wav = wav_mono(&pcm, 44_100);
        let prepared = prepare_sound_clip(&wav, SoundClipTrim::new(0, 500)).unwrap();
        assert_eq!(prepared.clip.duration_ms(), 500);
        assert_eq!(prepared.clip.frames().len(), 25);
    }

    #[test]
    fn a_high_frequency_source_does_not_alias_through_resampling() {
        let mut pcm = Vec::with_capacity(48_000);
        for index in 0..48_000 {
            let at = index as f32 / 96_000.0;
            let low = f32::sin(at * 1_000.0 * std::f32::consts::TAU) * 6_000.0;
            let high = f32::sin(at * 30_000.0 * std::f32::consts::TAU) * 6_000.0;
            pcm.push((low + high) as i16);
        }
        let wav = wav_mono(&pcm, 96_000);
        let prepared = prepare_sound_clip(&wav, SoundClipTrim::new(0, 500)).unwrap();
        let output: Vec<i16> = prepared
            .clip
            .frames()
            .iter()
            .flat_map(|frame| frame.iter().copied())
            .collect();
        let alias = amplitude_at(&output, 18_000.0);
        assert!(alias < 500.0, "30 kHz folded to 18 kHz at {alias}");
    }

    #[test]
    fn an_uploaded_ogg_opus_file_may_use_any_stream_serial() {
        let ogg = upload_ogg(0x1234_5678, Channels::Mono, 20, 500, SAMPLE_RATE_HZ, &[]);
        let prepared = prepare_sound_clip(&ogg, SoundClipTrim::new(0, 500)).unwrap();
        assert_eq!(prepared.clip.duration_ms(), 500);
    }

    #[test]
    fn an_uploaded_ogg_opus_file_may_carry_tags_comments_and_pictures() {
        let ogg = upload_ogg(
            CLIP_OGG_SERIAL,
            Channels::Mono,
            20,
            500,
            SAMPLE_RATE_HZ,
            &[
                b"ENCODER=test",
                b"METADATA_BLOCK_PICTURE=not-really-a-picture",
            ],
        );
        let prepared = prepare_sound_clip(&ogg, SoundClipTrim::new(0, 500)).unwrap();
        assert_eq!(prepared.clip.duration_ms(), 500);
    }

    #[test]
    fn an_uploaded_stereo_ogg_opus_file_downmixes_to_mono() {
        let ogg = upload_ogg(CLIP_OGG_SERIAL, Channels::Stereo, 20, 500, 44_100, &[]);
        let prepared = prepare_sound_clip(&ogg, SoundClipTrim::new(0, 500)).unwrap();
        assert_eq!(prepared.clip.duration_ms(), 500);
    }

    #[test]
    fn an_uploaded_ogg_opus_file_may_use_ten_millisecond_packets() {
        let ogg = upload_ogg(
            CLIP_OGG_SERIAL,
            Channels::Mono,
            10,
            500,
            SAMPLE_RATE_HZ,
            &[],
        );
        let prepared = prepare_sound_clip(&ogg, SoundClipTrim::new(0, 500)).unwrap();
        assert_eq!(prepared.clip.duration_ms(), 500);
    }

    #[test]
    fn a_source_longer_than_the_bound_is_refused_before_resampling() {
        // One thousand 1 Hz samples are 1,000 s of audio. Resampling them
        // first would allocate about 96 MB for a clip that can never pass
        // the five-second bound.
        let wav = wav_mono(&vec![0_i16; 1_000], 1);
        assert!(matches!(
            prepare_sound_clip(&wav, SoundClipTrim::new(0, 500)),
            Err(SoundClipError::Duration)
        ));
    }

    #[test]
    fn a_clip_with_more_packets_than_the_bound_is_refused_before_decoding() {
        let prepared = normalise(tone(4_800, 440.0, 0.2), 100).unwrap();
        let encoded = encode_sound_clip(&prepared.clip).unwrap();
        let (head, mut packets, _, serial) = demux_ogg(&encoded).unwrap();
        let tags = packets.remove(0);
        let audio = packets[0].clone();
        let many = vec![audio; usize::from(SOUND_CLIP_MAX_MS) / 20 + 50];
        let ogg = mux_ogg(serial, &head, &tags, &many, 312, 4_800).unwrap();
        assert!(ogg.len() <= SOUND_CLIP_MAX_BYTES);
        assert!(matches!(
            decode_sound_clip(&ogg),
            Err(SoundClipError::Corrupt)
        ));
    }

    #[test]
    fn true_peak_sees_inter_sample_overshoot() {
        // EBU Tech 3341's phase-shifted sine: samples sit at +/-0.707, but
        // the analogue waveform through them peaks at 1.0.
        let mut pcm = Vec::with_capacity(48_000);
        for index in 0..48_000 {
            let at = index as f32 / SAMPLE_RATE_HZ as f32;
            let phase = at * 12_000.0 * std::f32::consts::TAU + std::f32::consts::FRAC_PI_4;
            pcm.push((phase.sin() * 32_767.0) as i16);
        }
        let peak = true_peak_dbfs(&pcm);
        assert!(peak > -0.5, "true peak reported {peak} dBFS");
    }

    #[test]
    fn normalisation_keeps_an_inter_sample_peak_under_the_ceiling() {
        // A 10 ms high-frequency burst in a second of silence has a low
        // integrated loudness but a high peak, so the peak ceiling decides
        // the one gain.
        let mut pcm = vec![0_i16; 48_000];
        for (index, sample) in pcm.iter_mut().take(480).enumerate() {
            let phase = index as f32 / SAMPLE_RATE_HZ as f32 * 12_000.0 * std::f32::consts::TAU
                + std::f32::consts::FRAC_PI_4;
            *sample = (phase.sin() * 32_767.0) as i16;
        }
        let prepared = normalise(pcm, 1_000).unwrap();
        let output: Vec<i16> = prepared
            .clip
            .frames()
            .iter()
            .flat_map(|frame| frame.iter().copied())
            .collect();
        assert!(
            true_peak_dbfs(&output) <= SOUND_CLIP_TRUE_PEAK_DBTP + 0.1,
            "true peak {} dBTP",
            true_peak_dbfs(&output)
        );
    }

    #[test]
    fn corrupt_truncated_or_oversized_clips_are_refused() {
        let prepared = normalise(tone(4_800, 440.0, 0.2), 100).unwrap();
        let encoded = encode_sound_clip(&prepared.clip).unwrap();
        assert!(decode_sound_clip(&encoded[..encoded.len() - 1]).is_err());
        assert!(decode_sound_clip(b"OggS\x00\x02").is_err());
        assert!(matches!(
            decode_sound_clip(&vec![0; SOUND_CLIP_MAX_BYTES + 1]),
            Err(SoundClipError::TooLarge)
        ));
        assert!(matches!(
            prepare_sound_clip(
                &vec![0; SOUND_CLIP_MAX_SOURCE_BYTES + 1],
                SoundClipTrim::new(0, 100)
            ),
            Err(SoundClipError::TooLarge)
        ));
    }

    #[test]
    fn unsupported_source_formats_are_refused() {
        assert!(matches!(
            prepare_sound_clip(b"not audio", SoundClipTrim::new(0, 100)),
            Err(SoundClipError::SourceFormat)
        ));
    }
}

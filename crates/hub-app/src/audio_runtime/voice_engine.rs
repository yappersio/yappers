//! The media core of one voice session, free of transport and keys: one
//! [`VoiceSender`] fanned out to every link, one [`VoiceReceiver`] per remote
//! speaker and one [`VoiceMixer`] for playback, which plays each speaker at
//! the volume this device gave its person, and the sound of a screen share
//! this device watches at the stream volume and the soundboard's clips at
//! their own volumes. The session runtime drives it with explicit frame
//! times; so do its tests.
//!
//! ## Speakers and links
//!
//! A receiver belongs to a speaker, a remote device ([`VoiceSpeaker`]), and
//! plays at the volume this device gave the speaker's account. A link is
//! only a way its frames arrive. A mesh link carries its peer's voice;
//! P-VOICE-FORWARDERS adds forwarder links that carry several speakers, and
//! while a call switches between the two, one speaker's frames may arrive on
//! both. Its receiver drops the second copy of a frame by sequence, so the switch is never heard. A speaker's receiver takes the
//! binding of the link it was first heard on, its home link, and its
//! receiver reports go back on that link; a speaker stays while any link
//! still names it.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use hub_audio::{
    DecodedPlayout, EchoReference, EchoReport, FRAME_SAMPLES_PER_CHANNEL, MediaBinding,
    MediaDatagram, MeterReading, PeerVolume, PlayoutSource, PlayoutStats, ReceiverReport,
    VoiceBitrate, VoiceLinkId, VoiceMediaError, VoiceMixer, VoiceProcessingConfig, VoiceReceiver,
    VoiceSender, VoiceTuning,
};
use hub_core::ids::{AccountId, DeviceId};

use super::{LiveAudioTransportError, soundboard::SoundSender};

/// Whose voice a receiver plays: a remote participant's device, whichever
/// link its frames arrive on.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct VoiceSpeaker {
    pub(crate) account_id: AccountId,
    pub(crate) device_id: DeviceId,
}

/// Most peer links one voice session holds: every other participant of a
/// call of 75 (P-VOICE-FORWARDERS), a forwarder linked to all of them.
pub const MAX_VOICE_PEER_LINKS: usize = 74;
/// Most media forwarder links one voice session holds besides its peers.
pub const MAX_VOICE_GATEWAY_LINKS: usize = 1;

/// How long a speaker only forwarded to this device stays without a frame,
/// in 20 ms ticks: ten seconds.
const FORWARDED_IDLE_TICKS: u32 = 500;

/// This device's last frame encoded to a packet, what a large call signs
/// and sends its forwarders (P-VOICE-FORWARDERS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OwnFrame {
    pub(super) sequence: u64,
    pub(super) capture_timestamp_us: u64,
    /// The frame's own flags.
    pub(super) flags: u16,
    /// Its level as RFC 6464 counts it.
    pub(super) level: u8,
    /// It continues the packet before it.
    pub(super) voiced: bool,
    pub(super) payload: Vec<u8>,
}

/// What a voice link connects to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceLinkKind {
    /// Another participant's device.
    Peer,
    /// A media forwarder relaying for peers without a direct path.
    Gateway,
}

/// Playout and receiver-report totals of one link's remote sender.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct LinkReceiveMetrics {
    /// Ticks that played the sender's audio, concealment included.
    pub(super) playout_frames: u64,
    /// Ticks of decoded audio, stretched or not.
    pub(super) packet_frames: u64,
    /// Frames NetEq recovered from the next packet's in-band FEC.
    pub(super) fec_frames: u64,
    /// Ticks NetEq concealed (expand) or joined a concealment to the packet
    /// that arrived (merge).
    pub(super) plc_frames: u64,
    /// Ticks NetEq stretched decoded audio to follow the network's delay:
    /// accelerated to play a backlog off, or slowed before running dry.
    pub(super) stretched_frames: u64,
    /// Of those, the ticks that played a backlog off (accelerate).
    pub(super) accelerated_frames: u64,
    /// Audio NetEq concealed, in ms.
    pub(super) concealed_ms: u64,
    /// NetEq's playout delay, averaged over the ticks that played audio, and its most.
    pub(super) mean_delay_ms: u16,
    pub(super) max_delay_ms: u16,
    pub(super) received_frames: u64,
    pub(super) lost_frames: u64,
    pub(super) late_frames: u64,
    pub(super) max_jitter_ms: u16,
    pub(super) max_queue_frames: u16,
    /// The highest delay target NetEq set.
    pub(super) max_target_ms: u16,
}

impl LinkReceiveMetrics {
    /// Counts one tick that played the remote sender's audio.
    fn observe_playout(&mut self, source: PlayoutSource) {
        let counter = match source {
            PlayoutSource::Packet | PlayoutSource::ComfortNoise => &mut self.packet_frames,
            PlayoutSource::Accelerated | PlayoutSource::Decelerated => {
                self.packet_frames = self.packet_frames.saturating_add(1);
                if source == PlayoutSource::Accelerated {
                    self.accelerated_frames = self.accelerated_frames.saturating_add(1);
                }
                &mut self.stretched_frames
            }
            PlayoutSource::Concealed | PlayoutSource::Merge => &mut self.plc_frames,
        };
        *counter = counter.saturating_add(1);
        self.playout_frames = self.playout_frames.saturating_add(1);
    }

    /// Takes NetEq's own totals: its FEC recoveries and highest target.
    fn observe_stats(&mut self, stats: PlayoutStats) {
        self.fec_frames = stats.fec_packets_received;
        self.max_target_ms = self.max_target_ms.max(stats.max_target_delay_ms);
        self.concealed_ms = stats.concealed_samples / 48;
        let audio_ticks = stats
            .packet_ticks
            .saturating_add(stats.accelerated_ticks)
            .saturating_add(stats.decelerated_ticks)
            .saturating_add(stats.comfort_noise_ticks)
            .saturating_add(stats.merge_ticks)
            .saturating_add(stats.concealed_ticks);
        self.mean_delay_ms =
            u16::try_from(stats.delay_ms_total / audio_ticks.max(1)).unwrap_or(u16::MAX);
        self.max_delay_ms = stats.max_delay_ms;
    }

    fn observe_report(&mut self, report: ReceiverReport) {
        self.received_frames = self
            .received_frames
            .saturating_add(u64::from(report.received_frames));
        self.lost_frames = self
            .lost_frames
            .saturating_add(u64::from(report.lost_frames));
        self.late_frames = self
            .late_frames
            .saturating_add(u64::from(report.late_frames));
        self.max_jitter_ms = self.max_jitter_ms.max(report.jitter_ms);
        self.max_queue_frames = self.max_queue_frames.max(u16::from(report.queue_frames));
    }
}

struct EngineLink {
    kind: VoiceLinkKind,
    binding: MediaBinding,
    /// The speaker whose voice the link carries itself: its peer.
    peer: VoiceSpeaker,
    /// The lowest bitrate the shared encoder ran at while the link was up, for its
    /// end-of-call report: what an earlier link's loss did before it joined is not its own.
    min_bitrate_bps: u32,
}

/// One remote speaker (see the module doc).
struct Speaker {
    /// Its jitter buffer and decoder, under the binding of the link it was
    /// first heard on, whatever link a frame arrives on.
    receiver: VoiceReceiver,
    audible: bool,
    binding: MediaBinding,
    /// The link its receiver reports go back on: the first that named it,
    /// then, once that one leaves, another that still does.
    home: VoiceLinkId,
    /// Every link that names the speaker, the home link included.
    links: BTreeSet<VoiceLinkId>,
    metrics: LinkReceiveMetrics,
    /// Ticks since its last frame; a speaker only forwarded to this device
    /// leaves after [`FORWARDED_IDLE_TICKS`] of them.
    idle_ticks: u32,
    /// No link carries it as its peer: its frames come from a forwarder.
    forwarded: bool,
}

// About -48 dBFS RMS. Packet continuity alone also counts silence and DTX refreshes.
fn decoded_speech(pcm: &[i16], source: PlayoutSource) -> bool {
    if matches!(
        source,
        PlayoutSource::ComfortNoise | PlayoutSource::Concealed
    ) {
        return false;
    }
    let energy: i64 = pcm.iter().map(|&s| i64::from(s) * i64::from(s)).sum();
    energy > 128 * 128 * pcm.len() as i64
}

impl Speaker {
    fn new(
        link: VoiceLinkId,
        binding: MediaBinding,
        forwarded: bool,
    ) -> Result<Self, VoiceMediaError> {
        Ok(Self {
            receiver: VoiceReceiver::new(binding)?,
            audible: false,
            binding,
            home: link,
            links: BTreeSet::from([link]),
            metrics: LinkReceiveMetrics::default(),
            idle_ticks: 0,
            forwarded,
        })
    }

    /// Counts the receiver's last report and NetEq's totals into the metrics.
    fn finish_report(&mut self) {
        if let Some(report) = self.receiver.take_receiver_report() {
            self.metrics.observe_report(report);
        }
        self.metrics.observe_stats(self.receiver.stats());
    }
}

/// Muted, nothing is encoded or sent and receivers keep playing; the first
/// frame after unmuting marks the pause. Deafened, receivers keep draining
/// but nothing is mixed or played -- a watched stream's sound neither --
/// while sending still follows mute. Muting never touches a stream's sound.
pub(super) struct VoiceEngine {
    sender: VoiceSender,
    mixer: VoiceMixer<VoiceSpeaker, SoundSender>,
    links: BTreeMap<VoiceLinkId, EngineLink>,
    speakers: BTreeMap<VoiceSpeaker, Speaker>,
    muted: bool,
    deafened: bool,
    /// The last capture frame was voiced (plan slice V8): encoded to a packet
    /// that continues the packet before it.
    voiced: bool,
    /// The sequence of the last capture frame encoded to a packet.
    last_packet: Option<u64>,
    /// The level and gate of the last capture frame the capture chain
    /// processed, `None` when the last one never reached it (muted).
    capture: Option<MeterReading>,
    /// The last capture frame encoded to a packet, for a large call's signed
    /// frame; `None` when the last one was not.
    own: Option<OwnFrame>,
}

impl VoiceEngine {
    pub(super) fn new(
        processing: VoiceProcessingConfig,
        bitrate: VoiceBitrate,
    ) -> Result<Self, VoiceMediaError> {
        Ok(Self {
            sender: VoiceSender::new(processing, bitrate)?,
            mixer: VoiceMixer::new_with_sounds(),
            links: BTreeMap::new(),
            speakers: BTreeMap::new(),
            muted: false,
            deafened: false,
            voiced: false,
            last_packet: None,
            capture: None,
            own: None,
        })
    }

    /// Adds a link with its sending state, carrying `peer`'s voice, refusing
    /// one beyond [`MAX_VOICE_PEER_LINKS`] peers or
    /// [`MAX_VOICE_GATEWAY_LINKS`] gateways. A speaker heard for the first
    /// time gets its receiver under the link's binding; one already heard
    /// keeps its own.
    pub(super) fn add_link(
        &mut self,
        link: VoiceLinkId,
        kind: VoiceLinkKind,
        binding: MediaBinding,
        peer: VoiceSpeaker,
    ) -> Result<(), LiveAudioTransportError> {
        let capacity = match kind {
            VoiceLinkKind::Peer => MAX_VOICE_PEER_LINKS,
            VoiceLinkKind::Gateway => MAX_VOICE_GATEWAY_LINKS,
        };
        let holding = self
            .links
            .values()
            .filter(|state| state.kind == kind)
            .count();
        if holding >= capacity {
            return Err(LiveAudioTransportError::VoiceLinkCapacity);
        }
        if self.links.contains_key(&link) {
            return Err(VoiceMediaError::DuplicateLink.into());
        }
        let heard_first = if self.speakers.contains_key(&peer) {
            None
        } else {
            Some(Speaker::new(link, binding, false)?)
        };
        self.sender.add_link(link, binding.transport_epoch)?;
        match heard_first {
            Some(speaker) => {
                self.speakers.insert(peer, speaker);
            }
            None => {
                if let Some(speaker) = self.speakers.get_mut(&peer) {
                    speaker.links.insert(link);
                    speaker.forwarded = false;
                }
            }
        }
        self.links.insert(
            link,
            EngineLink {
                kind,
                binding,
                peer,
                min_bitrate_bps: self.sender.encoder_settings().bitrate_bps,
            },
        );
        Ok(())
    }

    /// Stops sending to the link and takes it from every speaker it names,
    /// leaving every other link as it was. A speaker no other link names
    /// leaves with it. Returns the totals of the link's peer, or `None` for a
    /// link not in the session.
    pub(super) fn remove_link(
        &mut self,
        link: VoiceLinkId,
    ) -> Result<Option<LinkReceiveMetrics>, VoiceMediaError> {
        let Some(state) = self.links.remove(&link) else {
            return Ok(None);
        };
        self.sender.remove_link(link)?;
        let peer_metrics = self.speakers.get_mut(&state.peer).map(|speaker| {
            speaker.finish_report();
            speaker.metrics
        });
        self.drop_link_from_speakers(link);
        self.rehome_speakers(link);
        Ok(peer_metrics)
    }

    /// Takes `link` from every speaker that names it, dropping each speaker
    /// no link names any more.
    fn drop_link_from_speakers(&mut self, link: VoiceLinkId) {
        let mut gone = Vec::new();
        for (key, speaker) in &mut self.speakers {
            if speaker.links.remove(&link) && speaker.links.is_empty() {
                gone.push(*key);
            }
        }
        for key in gone {
            self.speakers.remove(&key);
            self.mixer.forget(key);
        }
    }

    /// Gives each speaker whose home link `left` was a new home among the
    /// links still naming it. Its receiver plays on as it was, so nothing of
    /// it is lost or heard twice.
    fn rehome_speakers(&mut self, left: VoiceLinkId) {
        for speaker in self.speakers.values_mut() {
            if speaker.home == left
                && let Some(home) = speaker.links.first()
            {
                speaker.home = *home;
            }
        }
    }

    pub(super) fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub(super) fn set_deafened(&mut self, deafened: bool) {
        self.deafened = deafened;
    }

    /// Plays every speaker of `account_id` at `volume` from its next frame
    /// on; nothing for an account with no speaker in the session.
    pub(super) fn set_account_volume(&mut self, account_id: AccountId, volume: PeerVolume) {
        for speaker in self.speakers.keys() {
            if speaker.account_id == account_id {
                self.mixer.set_volume(*speaker, volume);
            }
        }
    }

    /// Retunes the capture chain from the next capture frame; nothing when
    /// it is tuned so already.
    pub(super) fn set_tuning(&mut self, tuning: VoiceTuning) -> Result<(), VoiceMediaError> {
        if self.sender.tuning() == tuning.clamped() {
            return Ok(());
        }
        self.sender.set_tuning(tuning)
    }

    /// How the echo canceller did since the last report, for the call's log.
    pub(super) fn take_echo_report(&mut self) -> Option<EchoReport> {
        self.sender.take_echo_report()
    }

    /// Encodes one capture frame once and addresses it to every link still
    /// sending, its echo taken off by `reference`, or by the mixes played so
    /// far without one. Empty while muted and for a frame left to
    /// discontinuous transmission.
    pub(super) fn encode_capture(
        &mut self,
        pcm: &[i16],
        reference: Option<&EchoReference>,
        capture_timestamp_us: u64,
        discontinuous: bool,
    ) -> Result<Vec<(VoiceLinkId, MediaDatagram)>, VoiceMediaError> {
        self.voiced = false;
        self.capture = None;
        self.own = None;
        if self.muted {
            return Ok(Vec::new());
        }
        let encoded = self.sender.encode_with_reference(
            pcm,
            reference,
            capture_timestamp_us,
            discontinuous,
        )?;
        self.capture = Some(self.sender.last_capture());
        let Some(frame) = encoded else {
            return Ok(Vec::new());
        };
        self.voiced = !frame.silence
            && self
                .last_packet
                .is_some_and(|last| frame.sequence == last.wrapping_add(1));
        self.last_packet = Some(frame.sequence);
        let outgoing = frame
            .recipients
            .iter()
            .filter_map(|recipient| {
                self.links
                    .get(&recipient.link)
                    .map(|state| (recipient.link, frame.datagram(*recipient, state.binding)))
            })
            .collect();
        // The frame's own payload moves into the copy a large call signs: one copy fewer.
        self.own = Some(OwnFrame {
            sequence: frame.sequence,
            capture_timestamp_us: frame.capture_timestamp_us,
            flags: frame.flags,
            level: frame.level,
            voiced: self.voiced,
            payload: frame.payload,
        });
        Ok(outgoing)
    }

    /// Whether the last capture frame [`Self::encode_capture`] took was
    /// voiced, whether or not any link was sending: encoded to a packet that
    /// continues the packet before it. A muted frame, one left to
    /// discontinuous transmission, and the first packet after a pause -- as
    /// the isolated packet discontinuous transmission sends now and then to
    /// refresh comfort noise is -- are not.
    pub(super) const fn last_frame_voiced(&self) -> bool {
        self.voiced
    }

    /// The level and gate of the last capture frame [`Self::encode_capture`]
    /// processed; `None` when it never reached the capture chain (muted).
    pub(super) const fn last_capture(&self) -> Option<MeterReading> {
        self.capture
    }

    pub(super) fn last_capture_speech(&self) -> bool {
        self.capture.is_some() && self.sender.last_capture_speech()
    }

    /// The last capture frame [`Self::encode_capture`] encoded to a packet,
    /// as a large call signs it; `None` when the last one was not.
    pub(super) const fn last_encoded(&self) -> Option<&OwnFrame> {
        self.own.as_ref()
    }

    /// Queues one frame from the link's peer. A frame for a link no longer in
    /// the session was in flight when it left and is dropped; a copy of a
    /// frame already queued from another link is dropped by its receiver.
    pub(super) fn ingest(
        &mut self,
        link: VoiceLinkId,
        mut frame: MediaDatagram,
        arrival_timestamp_us: u64,
    ) -> Result<(), VoiceMediaError> {
        let Some(peer) = self.links.get(&link).map(|state| state.peer) else {
            return Ok(());
        };
        let Some(speaker) = self.speakers.get_mut(&peer) else {
            return Ok(());
        };
        // The link checked the frame against its own binding; the speaker's
        // receiver may hold another link's.
        frame.binding = speaker.binding;
        speaker.idle_ticks = 0;
        drop_refused(speaker.receiver.ingest(&frame, arrival_timestamp_us));
        Ok(())
    }

    /// Queues one frame of `speaker`'s that a forwarder sent on `link`
    /// (P-VOICE-FORWARDERS), its signature checked by the caller. A speaker
    /// heard here first gets a receiver under the link's binding; its
    /// reports go to that forwarder. Nothing for a link not in the session. Whether the
    /// speaker was created by this frame, so the caller sets its local volume.
    pub(super) fn ingest_forwarded(
        &mut self,
        link: VoiceLinkId,
        speaker: VoiceSpeaker,
        mut frame: MediaDatagram,
        arrival_timestamp_us: u64,
    ) -> Result<bool, VoiceMediaError> {
        let Some(binding) = self.links.get(&link).map(|state| state.binding) else {
            return Ok(false);
        };
        let mut created = false;
        let heard = match self.speakers.entry(speaker) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                created = true;
                entry.insert(Speaker::new(link, binding, true)?)
            }
        };
        heard.links.insert(link);
        frame.binding = heard.binding;
        heard.idle_ticks = 0;
        drop_refused(heard.receiver.ingest(&frame, arrival_timestamp_us));
        Ok(created)
    }

    pub(super) fn audible_speakers(&self) -> impl Iterator<Item = VoiceSpeaker> + '_ {
        self.speakers
            .iter()
            .filter_map(|(key, speaker)| speaker.audible.then_some(*key))
    }

    /// The accounts of every speaker in the session, a forwarded one included.
    pub(super) fn speaker_accounts(&self) -> std::collections::BTreeSet<AccountId> {
        self.speakers
            .keys()
            .map(|speaker| speaker.account_id)
            .collect()
    }

    /// Whether `speaker` has a receiver in the session.
    pub(super) fn has_speaker(&self, speaker: VoiceSpeaker) -> bool {
        self.speakers.contains_key(&speaker)
    }

    /// Drops `speaker` when only forwarders carry it: it left the call or
    /// may no longer be heard. A link's own peer stays with its link.
    pub(super) fn forget_forwarded(&mut self, speaker: VoiceSpeaker) {
        if self
            .speakers
            .get(&speaker)
            .is_some_and(|state| state.forwarded)
        {
            self.speakers.remove(&speaker);
            self.mixer.forget(speaker);
        }
    }

    /// Plays a watched stream's sound at `volume` from its next frame on.
    pub(super) fn set_stream_volume(&mut self, volume: PeerVolume) {
        self.mixer.set_stream_volume(volume);
    }

    /// Plays every soundboard clip at `volume` from its next frame on.
    pub(super) fn set_sound_master_volume(&mut self, volume: PeerVolume) {
        self.mixer.set_sound_master_volume(volume);
    }

    /// Plays `sender`'s soundboard clips at `volume`, before the master
    /// volume, from their next frame on.
    pub(super) fn set_sound_volume(&mut self, sender: SoundSender, volume: PeerVolume) {
        self.mixer.set_sound_volume(sender, volume);
    }

    /// Plays one 20 ms tick: every receiver advances, and unless deafened
    /// their frames, the watched stream's sound `stream` when it has a frame
    /// and this tick's soundboard frames `sounds` are mixed into one
    /// playback frame, which also becomes the echo canceller's far-end
    /// reference for a capture that brings none; so does the silence of a
    /// tick that plays nothing. Deafened, the sounds are discarded as voice
    /// is. `None` when nothing plays.
    pub(super) fn playout(
        &mut self,
        stream: Option<&[i16]>,
        sounds: &[(SoundSender, [i16; FRAME_SAMPLES_PER_CHANNEL])],
    ) -> Result<Option<Vec<i16>>, VoiceMediaError> {
        let mut frames = Vec::with_capacity(self.speakers.len());
        for (key, speaker) in &mut self.speakers {
            speaker.idle_ticks = speaker.idle_ticks.saturating_add(1);
            speaker.audible = false;
            if let DecodedPlayout::Frame { pcm, source } = speaker.receiver.playout()? {
                speaker.audible = decoded_speech(pcm, source);
                speaker.metrics.observe_playout(source);
                frames.push((*key, pcm, source != PlayoutSource::ComfortNoise));
            }
        }
        let mix = if self.deafened {
            None
        } else {
            let played = frames
                .iter()
                .map(|(key, pcm, speaking)| (*key, *pcm, *speaking));
            let sounds = sounds.iter().map(|(sender, pcm)| (*sender, pcm.as_slice()));
            // At most the three loudest speakers, as WebRTC mixes (`hub_audio::MAX_MIXED_VOICES`).
            self.mixer.mix_voices_with_sounds(played, stream, sounds)?
        };
        drop(frames);
        let idle: Vec<VoiceSpeaker> = self
            .speakers
            .iter()
            .filter(|(_, speaker)| speaker.forwarded && speaker.idle_ticks >= FORWARDED_IDLE_TICKS)
            .map(|(key, _)| *key)
            .collect();
        for key in idle {
            self.speakers.remove(&key);
            self.mixer.forget(key);
        }
        self.sender
            .feed_render(mix.as_deref().unwrap_or(&[0; FRAME_SAMPLES_PER_CHANNEL]));
        Ok(mix)
    }

    /// Every speaker's receiver report for the frames played since the last
    /// one, counted into its totals, for the speaker's home link and under
    /// that link's transport epoch, the one its sender expects there.
    pub(super) fn take_receiver_reports(&mut self) -> Vec<(VoiceLinkId, ReceiverReport)> {
        self.speakers
            .values_mut()
            .filter_map(|speaker| {
                let mut report = speaker.receiver.take_receiver_report()?;
                speaker.metrics.observe_report(report);
                report.transport_epoch = self.links.get(&speaker.home)?.binding.transport_epoch;
                Some((speaker.home, report))
            })
            .collect()
    }

    /// Carries each frame again with the next (RFC 2198 RED), shedding it
    /// first when the call's floor is not enough.
    pub(super) fn set_redundancy(&mut self, redundancy: bool) -> Result<(), VoiceMediaError> {
        self.sender.set_redundancy(redundancy)
    }

    /// Whether the shared sender's frames carry redundancy (RED) now.
    pub(super) fn redundancy_on(&self) -> bool {
        self.sender.redundancy_on()
    }

    /// The shared encoder's settings now.
    pub(super) const fn encoder_settings(&self) -> hub_audio::EncoderSettings {
        self.sender.encoder_settings()
    }

    /// Applies a report the link's remote receiver sent about our frames.
    pub(super) fn apply_receiver_report(
        &mut self,
        link: VoiceLinkId,
        report: ReceiverReport,
    ) -> Result<(), VoiceMediaError> {
        self.sender.apply_receiver_report(link, report)?;
        let bitrate_bps = self.sender.encoder_settings().bitrate_bps;
        for state in self.links.values_mut() {
            state.min_bitrate_bps = state.min_bitrate_bps.min(bitrate_bps);
        }
        Ok(())
    }

    /// The lowest bitrate the shared encoder ran at while `link` was up, `None` for a link
    /// not in the session.
    pub(super) fn link_min_bitrate_bps(&self, link: VoiceLinkId) -> Option<u32> {
        self.links.get(&link).map(|state| state.min_bitrate_bps)
    }
}

/// A frame the speaker's buffer refuses -- a time out of line, a bad size, another binding -- is
/// dropped as a lost one is: one bad frame never ends the link that carried it.
fn drop_refused<T>(ingested: Result<T, VoiceMediaError>) {
    if let Err(error) = ingested {
        tracing::debug!(?error, "voice: a received frame was refused and dropped");
    }
}

#[cfg(test)]
mod tests;

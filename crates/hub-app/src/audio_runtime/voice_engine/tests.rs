use std::{sync::Arc, time::Duration};

use hub_audio::{FLAG_DISCONTINUOUS, FRAME_SAMPLES_PER_CHANNEL, decode_media_datagram};
use hub_core::{
    audio::{AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext},
    audio_media::decode_encrypted_media_datagram,
    ids::{AccountId, AudioSessionId, DeviceId, ManifestId},
    limits::{
        AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS, AUDIO_MAX_DURATION_MS,
        AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};

use super::super::{AudioMediaCipher, MediaPeer, transport::seal_media_datagram};
use super::*;

const EPOCH: u32 = 7;
const START_US: u64 = 1_000_000;
const FRAME_US: u64 = 20_000;
const NOW_MS: u64 = 1_700_000_000_000;

/// No processing stage, so synthetic tones reach the encoder unchanged.
fn plain_processing() -> VoiceProcessingConfig {
    VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    }
}

fn engine() -> VoiceEngine {
    VoiceEngine::new(plain_processing(), VoiceBitrate::default()).unwrap()
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

/// The device `marker` of account `marker`.
fn speaker(marker: u8) -> VoiceSpeaker {
    VoiceSpeaker {
        account_id: account(marker),
        device_id: DeviceId::from_bytes([marker; 32]),
    }
}

fn binding(marker: u8) -> MediaBinding {
    MediaBinding {
        session_id: [marker; 16],
        transport_epoch: EPOCH,
    }
}

fn timestamp(tick: u64) -> u64 {
    START_US + tick * FRAME_US
}

fn tone(frequency_hz: u32) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * frequency_hz as f32 * sample as f32 / 48_000.0;
            (phase.sin() * 8_000.0) as i16
        })
        .collect()
}

/// The sender at the far end of one link, speaking a steady tone.
struct Remote {
    sender: VoiceSender,
    binding: MediaBinding,
    speech: Vec<i16>,
}

impl Remote {
    fn new(marker: u8) -> Self {
        let mut sender = VoiceSender::new(plain_processing(), VoiceBitrate::default()).unwrap();
        sender.add_link(VoiceLinkId::new(0), EPOCH).unwrap();
        Self {
            sender,
            binding: binding(marker),
            // A third of `tone`'s level: each receiver's AGC adds 6 dB of makeup, and three
            // speakers must still mix under the limiter for volumes to scale linearly.
            speech: tone(300 + u32::from(marker) * 50)
                .into_iter()
                .map(|sample| sample / 3)
                .collect(),
        }
    }

    fn frame(&mut self, tick: u64) -> MediaDatagram {
        let frame = self
            .sender
            .encode(&self.speech, timestamp(tick), false)
            .unwrap()
            .expect("a tone is never left to DTX");
        frame.datagram(frame.recipients[0], self.binding)
    }
}

fn media_peer(account_id: AccountId, device: &DeviceKeyBundle) -> MediaPeer {
    MediaPeer {
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
    }
}

fn participant(marker: u8) -> AudioParticipant {
    AudioParticipant {
        account_id: AccountId::from_bytes([marker; 32]),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        manifest_id: ManifestId::from_bytes([marker; 32]),
    }
}

fn context(marker: u8) -> AudioSessionContext {
    AudioSessionContext {
        session_id: AudioSessionId::from_bytes([marker; 16]),
        offerer: participant(1),
        answerer: participant(2),
        scope: AudioScope {
            kind: AudioScopeKind::DIRECT,
            room_id: None,
            room_authority: None,
        },
        codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        channels: AUDIO_CHANNELS,
        sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
        frame_duration_ms: AUDIO_FRAME_DURATION_MS,
        min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
        max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
        max_duration_ms: AUDIO_MAX_DURATION_MS,
    }
}

/// One link's two ends with their media keys exchanged: our cipher seals,
/// the peer's opens.
struct SealedLink {
    link: VoiceLinkId,
    binding: MediaBinding,
    speaker: VoiceSpeaker,
    local: AudioMediaCipher,
    peer: AudioMediaCipher,
}

fn sealed_links(count: u8) -> BTreeMap<VoiceLinkId, SealedLink> {
    let local_device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
    let local_account = AccountId::from_bytes([200; 32]);
    (1..=count)
        .map(|marker| {
            let peer_device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
            let peer_account = AccountId::from_bytes([marker; 32]);
            let context = context(marker);
            let (mut local, local_grant) = AudioMediaCipher::bootstrap(
                Arc::clone(&local_device),
                local_account,
                media_peer(peer_account, &peer_device),
                context,
                &mut OsEntropy,
                NOW_MS,
            )
            .unwrap();
            let (mut peer, peer_grant) = AudioMediaCipher::bootstrap(
                peer_device,
                peer_account,
                media_peer(local_account, &local_device),
                context,
                &mut OsEntropy,
                NOW_MS,
            )
            .unwrap();
            local
                .install_peer_grant(&peer_grant, NOW_MS, &mut OsEntropy)
                .unwrap();
            peer.install_peer_grant(&local_grant, NOW_MS, &mut OsEntropy)
                .unwrap();
            let link = VoiceLinkId::new(u64::from(marker));
            (
                link,
                SealedLink {
                    link,
                    binding: binding(marker),
                    speaker: speaker(marker),
                    local,
                    peer,
                },
            )
        })
        .collect()
}

fn engine_with(
    links: &BTreeMap<VoiceLinkId, SealedLink>,
    processing: VoiceProcessingConfig,
) -> VoiceEngine {
    let mut engine = VoiceEngine::new(processing, VoiceBitrate::default()).unwrap();
    for sealed in links.values() {
        engine
            .add_link(
                sealed.link,
                VoiceLinkKind::Peer,
                sealed.binding,
                sealed.speaker,
            )
            .unwrap();
    }
    engine
}

#[test]
fn session_metrics_include_partial_reports_and_saturate() {
    let mut metrics = LinkReceiveMetrics {
        playout_frames: u64::MAX,
        packet_frames: u64::MAX,
        ..LinkReceiveMetrics::default()
    };
    metrics.observe_playout(PlayoutSource::Packet);
    metrics.observe_playout(PlayoutSource::Concealed);
    metrics.observe_report(ReceiverReport {
        transport_epoch: 2,
        highest_sequence: 3,
        received_frames: 2,
        lost_frames: 1,
        late_frames: 1,
        jitter_ms: 19,
        queue_frames: 3,
        send_pressure_drops: 0,
        rtt_ms: 0,
        interval_ms: hub_audio::RECEIVER_REPORT_INTERVAL_MS,
    });
    metrics.observe_report(ReceiverReport {
        transport_epoch: 2,
        highest_sequence: 4,
        received_frames: 1,
        lost_frames: 0,
        late_frames: 0,
        jitter_ms: 7,
        queue_frames: 1,
        send_pressure_drops: 0,
        rtt_ms: 0,
        interval_ms: hub_audio::RECEIVER_REPORT_INTERVAL_MS,
    });

    assert_eq!(metrics.playout_frames, u64::MAX);
    assert_eq!(metrics.packet_frames, u64::MAX);
    assert_eq!(metrics.plc_frames, 1);
    assert_eq!(metrics.received_frames, 3);
    assert_eq!(metrics.lost_frames, 1);
    assert_eq!(metrics.late_frames, 1);
    assert_eq!(metrics.max_jitter_ms, 19);
    assert_eq!(metrics.max_queue_frames, 3);
}

#[test]
fn link_removed_mid_session_stops_its_receiver_and_sending_without_disturbing_the_others() {
    let links = [1, 2, 3].map(VoiceLinkId::new);
    let mut engine = engine();
    let mut remotes = Vec::new();
    for (index, link) in links.iter().enumerate() {
        let marker = index as u8 + 1;
        engine
            .add_link(*link, VoiceLinkKind::Peer, binding(marker), speaker(marker))
            .unwrap();
        remotes.push(Remote::new(marker));
    }
    let speech = tone(440);
    let mut sent = BTreeMap::<VoiceLinkId, Vec<MediaDatagram>>::new();

    for tick in 0..40_u64 {
        if tick == 20 {
            let removed = engine
                .remove_link(links[1])
                .unwrap()
                .expect("link was in the session");
            assert_eq!(removed.playout_frames, 20);
        }
        for (link, remote) in links.iter().zip(&mut remotes) {
            // The removed link's frames still in flight are dropped.
            engine
                .ingest(*link, remote.frame(tick), timestamp(tick))
                .unwrap();
        }
        let mix = engine.playout(None, &[]).unwrap();
        // NetEq plays a frame the tick it arrives.
        assert!(mix.is_some(), "playback at tick {tick}");
        for (link, frame) in engine
            .encode_capture(&speech, None, timestamp(tick), false)
            .unwrap()
        {
            sent.entry(link).or_default().push(frame);
        }
    }

    assert_eq!(sent[&links[1]].len(), 20);
    assert!(engine.remove_link(links[1]).unwrap().is_none());
    for link in [links[0], links[2]] {
        let frames = &sent[&link];
        assert_eq!(frames.len(), 40);
        for pair in frames.windows(2) {
            assert_eq!(pair[1].sequence, pair[0].sequence + 1);
            assert_eq!(pair[1].flags & FLAG_DISCONTINUOUS, 0);
        }
        let metrics = engine.remove_link(link).unwrap().unwrap();
        assert_eq!(metrics.playout_frames, 40);
        assert_eq!(metrics.packet_frames, 40);
        assert_eq!(metrics.lost_frames, 0);
    }
}

#[test]
fn mute_sends_nothing_and_keeps_playing_then_marks_the_pause() {
    let link = VoiceLinkId::new(1);
    let mut engine = engine();
    engine
        .add_link(link, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    let mut remote = Remote::new(1);
    let speech = tone(440);
    let mut sent = Vec::new();

    for tick in 0..30_u64 {
        let muted = (10..20).contains(&tick);
        engine.set_muted(muted);
        engine
            .ingest(link, remote.frame(tick), timestamp(tick))
            .unwrap();
        let mix = engine.playout(None, &[]).unwrap();
        // NetEq plays a frame the tick it arrives.
        assert!(mix.is_some(), "playback at tick {tick}");
        let outgoing = engine
            .encode_capture(&speech, None, timestamp(tick), false)
            .unwrap();
        assert_eq!(outgoing.is_empty(), muted, "sending at tick {tick}");
        sent.extend(outgoing.into_iter().map(|(_, frame)| frame));
    }

    assert_eq!(sent.len(), 20);
    assert_eq!(sent[9].sequence, 10);
    assert_eq!(sent[9].flags & FLAG_DISCONTINUOUS, 0);
    assert_eq!(sent[10].sequence, 21);
    assert_ne!(sent[10].flags & FLAG_DISCONTINUOUS, 0);
    assert_eq!(sent[11].flags & FLAG_DISCONTINUOUS, 0);
}

#[test]
fn deafen_plays_nothing_while_receivers_drain_and_sending_follows_mute() {
    let link = VoiceLinkId::new(1);
    let mut engine = engine();
    engine
        .add_link(link, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    let mut remote = Remote::new(1);
    let speech = tone(440);

    for tick in 0..30_u64 {
        let deafened = (10..20).contains(&tick);
        engine.set_deafened(deafened);
        engine
            .ingest(link, remote.frame(tick), timestamp(tick))
            .unwrap();
        let mix = engine.playout(None, &[]).unwrap();
        assert_eq!(mix.is_some(), !deafened, "playback at tick {tick}");
        let outgoing = engine
            .encode_capture(&speech, None, timestamp(tick), false)
            .unwrap();
        assert_eq!(outgoing.len(), 1, "sending continues while deafened");
    }

    engine.set_deafened(true);
    engine.set_muted(true);
    engine
        .ingest(link, remote.frame(30), timestamp(30))
        .unwrap();
    assert!(engine.playout(None, &[]).unwrap().is_none());
    assert!(
        engine
            .encode_capture(&speech, None, timestamp(30), false)
            .unwrap()
            .is_empty()
    );

    let metrics = engine.remove_link(link).unwrap().unwrap();
    assert_eq!(metrics.playout_frames, 31);
    assert_eq!(metrics.packet_frames, 31);
    assert_eq!(metrics.lost_frames, 0);
}

#[test]
fn session_holds_74_peer_links_and_one_gateway() {
    let mut engine = engine();
    for index in 0..MAX_VOICE_PEER_LINKS as u8 {
        engine
            .add_link(
                VoiceLinkId::new(u64::from(index)),
                VoiceLinkKind::Peer,
                binding(index + 1),
                speaker(index + 1),
            )
            .unwrap();
    }
    assert!(matches!(
        engine.add_link(
            VoiceLinkId::new(1_000),
            VoiceLinkKind::Peer,
            binding(201),
            speaker(201)
        ),
        Err(LiveAudioTransportError::VoiceLinkCapacity)
    ));
    engine
        .add_link(
            VoiceLinkId::new(2_000),
            VoiceLinkKind::Gateway,
            binding(202),
            speaker(202),
        )
        .unwrap();
    assert!(matches!(
        engine.add_link(
            VoiceLinkId::new(2_001),
            VoiceLinkKind::Gateway,
            binding(203),
            speaker(203)
        ),
        Err(LiveAudioTransportError::VoiceLinkCapacity)
    ));

    engine.remove_link(VoiceLinkId::new(0)).unwrap().unwrap();
    engine
        .add_link(
            VoiceLinkId::new(1_000),
            VoiceLinkKind::Peer,
            binding(201),
            speaker(201),
        )
        .unwrap();
}

#[test]
fn only_audible_decoded_voice_lights_the_remote_indicator() {
    let tone = tone(440);
    assert!(decoded_speech(&tone, PlayoutSource::Packet));
    assert!(!decoded_speech(&tone, PlayoutSource::ComfortNoise));
    assert!(!decoded_speech(&tone, PlayoutSource::Concealed));
    assert!(!decoded_speech(
        &[0; FRAME_SAMPLES_PER_CHANNEL],
        PlayoutSource::Packet
    ));
    assert!(!decoded_speech(
        &[40; FRAME_SAMPLES_PER_CHANNEL],
        PlayoutSource::Packet
    ));
}

#[test]
fn actual_capture_speech_is_independent_of_silence_packet_emission() {
    let mut engine = engine();
    let silence = [0; FRAME_SAMPLES_PER_CHANNEL];
    for tick in 0..64 {
        engine
            .encode_capture(&silence, None, timestamp(tick), false)
            .unwrap();
        assert!(
            !engine.last_capture_speech(),
            "silence cannot reset idle whether Opus emits a packet or not"
        );
    }
    engine
        .encode_capture(&tone(440), None, timestamp(64), false)
        .unwrap();
    assert!(
        engine.last_capture_speech(),
        "positive capture through non-AI gate resets idle"
    );
    engine.set_muted(true);
    engine
        .encode_capture(&tone(440), None, timestamp(65), false)
        .unwrap();
    assert!(
        !engine.last_capture_speech(),
        "muted old capture metadata never resets idle"
    );
}

/// Plan slice V8: a frame is voiced when it continues the packet before it,
/// with or without a link to send it on; neither a muted frame nor the first
/// packet after a pause is.
#[test]
fn only_a_packet_continuing_the_one_before_is_voiced() {
    let mut engine = engine();
    engine
        .encode_capture(&tone(440), None, timestamp(0), false)
        .unwrap();
    assert!(
        !engine.last_frame_voiced(),
        "a first packet may be a lone comfort noise refresh"
    );
    engine
        .encode_capture(&tone(440), None, timestamp(1), false)
        .unwrap();
    assert!(engine.last_frame_voiced(), "speech goes on, with no link");

    engine.set_muted(true);
    engine
        .encode_capture(&tone(440), None, timestamp(2), false)
        .unwrap();
    assert!(!engine.last_frame_voiced(), "a muted frame is never voiced");
    engine.set_muted(false);
    engine
        .encode_capture(&tone(440), None, timestamp(3), false)
        .unwrap();
    assert!(
        !engine.last_frame_voiced(),
        "speech after a pause starts anew"
    );
    engine
        .encode_capture(&tone(440), None, timestamp(4), false)
        .unwrap();
    assert!(engine.last_frame_voiced());
}

#[test]
fn one_encode_is_sealed_once_for_each_of_74_links() {
    let mut links = sealed_links(74);
    let mut engine = engine_with(&links, plain_processing());

    let outgoing = engine
        .encode_capture(&tone(440), None, timestamp(0), false)
        .unwrap();
    assert_eq!(outgoing.len(), 74);
    let payload = &outgoing[0].1.payload;
    for (link, frame) in &outgoing {
        assert_eq!(frame.sequence, 1);
        assert_eq!(&frame.payload, payload);
        let sealed = links.get_mut(link).unwrap();
        assert_eq!(frame.binding, sealed.binding);
        let wire = seal_media_datagram(&mut sealed.local, frame, NOW_MS).unwrap();
        let envelope = decode_encrypted_media_datagram(&wire).unwrap();
        let plaintext = sealed.peer.open_frame(&envelope, NOW_MS).unwrap();
        assert_eq!(
            &decode_media_datagram(&plaintext, sealed.binding).unwrap(),
            frame
        );
    }
}

/// Amplitude of the component at `frequency_hz` in one 20 ms frame; the tones
/// here sit on multiples of 50 Hz, whole cycles in a frame.
fn tone_amplitude(pcm: &[i16], frequency_hz: u32) -> f64 {
    let (mut real, mut imaginary) = (0.0_f64, 0.0_f64);
    for (index, sample) in pcm.iter().enumerate() {
        let phase = std::f64::consts::TAU * f64::from(frequency_hz) * index as f64 / 48_000.0;
        real += f64::from(*sample) * phase.cos();
        imaginary -= f64::from(*sample) * phase.sin();
    }
    2.0 * real.hypot(imaginary) / pcm.len() as f64
}

/// Two remote senders of steady tones (350 and 400 Hz) heard through an
/// engine for a second: the mean amplitude of each in the mix once playout
/// runs, after `tune` set the volumes.
fn heard_amplitudes(tune: impl FnOnce(&mut VoiceEngine, [AccountId; 2])) -> (f64, f64) {
    let links = [1, 2].map(VoiceLinkId::new);
    let mut engine = engine();
    let mut remotes = Vec::new();
    for (index, link) in links.iter().enumerate() {
        let marker = index as u8 + 1;
        engine
            .add_link(*link, VoiceLinkKind::Peer, binding(marker), speaker(marker))
            .unwrap();
        remotes.push(Remote::new(marker));
    }
    tune(&mut engine, [account(1), account(2)]);
    let (mut first, mut second, mut counted) = (0.0, 0.0, 0.0);
    for tick in 0..50_u64 {
        for (link, remote) in links.iter().zip(&mut remotes) {
            engine
                .ingest(*link, remote.frame(tick), timestamp(tick))
                .unwrap();
        }
        let mix = engine.playout(None, &[]).unwrap();
        if let Some(mix) = mix.filter(|_| tick >= 20) {
            first += tone_amplitude(&mix, 350);
            second += tone_amplitude(&mix, 400);
            counted += 1.0;
        }
    }
    (first / counted, second / counted)
}

#[test]
fn a_speaker_plays_at_the_volume_set_for_its_account_and_only_that_one() {
    let (first, second) = heard_amplitudes(|_, _| {});
    assert!(first > 1_000.0 && second > 1_000.0, "{first} {second}");

    let (muted, boosted) = heard_amplitudes(|engine, accounts| {
        engine.set_account_volume(
            accounts[0],
            PeerVolume {
                gain_percent: 100,
                muted: true,
            },
        );
        engine.set_account_volume(
            accounts[1],
            PeerVolume {
                gain_percent: 200,
                muted: false,
            },
        );
    });
    assert!(
        muted < first / 20.0,
        "the muted person is not heard: {muted}"
    );
    assert!(
        (boosted / second - 2.0).abs() < 0.2,
        "the other plays twice as loud: {boosted} against {second}"
    );

    let (halved, _) = heard_amplitudes(|engine, accounts| {
        engine.set_account_volume(
            accounts[0],
            PeerVolume {
                gain_percent: 50,
                muted: false,
            },
        );
    });
    assert!(
        (halved / first - 0.5).abs() < 0.1,
        "{halved} against {first}"
    );
}

#[test]
fn a_volume_for_a_speaker_that_left_or_never_was_is_dropped() {
    let link = VoiceLinkId::new(1);
    let mut engine = engine();
    let muted = PeerVolume {
        gain_percent: 100,
        muted: true,
    };
    engine.set_account_volume(account(1), muted);
    engine
        .add_link(link, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    let mut remote = Remote::new(1);
    let mut heard = 0.0;
    for tick in 0..30_u64 {
        engine
            .ingest(link, remote.frame(tick), timestamp(tick))
            .unwrap();
        if let Some(mix) = engine.playout(None, &[]).unwrap().filter(|_| tick >= 10) {
            heard += tone_amplitude(&mix, 350);
        }
    }
    assert!(
        heard > 10_000.0,
        "a volume set before the link was there is not kept: {heard}"
    );

    engine.set_account_volume(account(1), muted);
    engine.remove_link(link).unwrap().unwrap();
    engine
        .add_link(link, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    let mut remote = Remote::new(1);
    let mut heard = 0.0;
    for tick in 0..30_u64 {
        engine
            .ingest(link, remote.frame(tick), timestamp(tick))
            .unwrap();
        if let Some(mix) = engine.playout(None, &[]).unwrap().filter(|_| tick >= 10) {
            heard += tone_amplitude(&mix, 350);
        }
    }
    assert!(
        heard > 10_000.0,
        "a link that left takes its volume with it: {heard}"
    );
}

#[test]
fn the_capture_reading_follows_the_frames_the_chain_processed() {
    let mut engine = engine();
    assert_eq!(engine.last_capture(), None, "nothing processed yet");

    engine
        .encode_capture(&tone(440), None, timestamp(0), false)
        .unwrap();
    let reading = engine.last_capture().expect("the frame was processed");
    assert!(reading.open);
    assert!((0.6..0.9).contains(&reading.level), "{}", reading.level);

    engine.set_muted(true);
    engine
        .encode_capture(&tone(440), None, timestamp(1), false)
        .unwrap();
    assert_eq!(
        engine.last_capture(),
        None,
        "a muted frame never reaches the chain"
    );
}

#[test]
fn a_retune_reaches_the_capture_chain_once_and_holds_back_what_is_too_quiet() {
    let mut engine = engine();
    let tuning = VoiceTuning {
        ai_noise_suppression: false,
        gate_sensitivity: 100,
    };
    engine.set_tuning(tuning).unwrap();
    engine.set_tuning(tuning).unwrap();
    for tick in 0..5_u64 {
        engine
            .encode_capture(&tone(440), None, timestamp(tick), false)
            .unwrap();
    }
    let reading = engine.last_capture().unwrap();
    assert!(
        !reading.open,
        "a tone below the top of the scale is held back"
    );
    assert!(reading.level > 0.6);

    engine
        .set_tuning(VoiceTuning {
            gate_sensitivity: 0,
            ..tuning
        })
        .unwrap();
    engine
        .encode_capture(&tone(440), None, timestamp(5), false)
        .unwrap();
    assert!(engine.last_capture().unwrap().open);
}

/// Run with `cargo test -p hub-app --release fan_out_to_74_links -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: measures and prints the per-frame fan-out cost"]
fn fan_out_to_74_links_fits_the_frame_budget() {
    const FRAMES: u32 = 500;
    let budget = Duration::from_millis(u64::from(hub_audio::FRAME_DURATION_MS));
    let mut links = sealed_links(74);
    let mut engine = engine_with(&links, VoiceProcessingConfig::default());
    let speech = tone(440);

    let mut total = Duration::ZERO;
    let mut worst = Duration::ZERO;
    let mut encoded_frames = 0_usize;
    let mut sealed_frames = 0_usize;
    for tick in 0..u64::from(FRAMES) {
        let started = std::time::Instant::now();
        let outgoing = engine
            .encode_capture(&speech, None, timestamp(tick), false)
            .unwrap();
        for (link, frame) in &outgoing {
            let sealed = links.get_mut(link).unwrap();
            seal_media_datagram(&mut sealed.local, frame, NOW_MS).unwrap();
            sealed_frames += 1;
        }
        let elapsed = started.elapsed();
        total += elapsed;
        worst = worst.max(elapsed);
        encoded_frames += usize::from(!outgoing.is_empty());
    }

    let average = total / FRAMES;
    println!(
        "fan-out to 74 links: {encoded_frames} frames encoded once and sealed {sealed_frames} \
         times, average {average:?} and worst {worst:?} per 20 ms frame"
    );
    assert!(encoded_frames > 0);
    assert_eq!(sealed_frames, 74 * encoded_frames);
    assert!(
        average < budget,
        "fan-out average {average:?} exceeds the {budget:?} frame budget"
    );
}

#[test]
fn a_watched_streams_sound_plays_at_its_own_volume_and_deafen_silences_it() {
    let mut engine = engine();
    let sound = vec![3_000_i16; FRAME_SAMPLES_PER_CHANNEL];
    // Alone in the call, the stream's sound is what plays.
    assert_eq!(
        engine.playout(Some(&sound), &[]).unwrap(),
        Some(sound.clone())
    );
    // Muting the microphone never touches it.
    engine.set_muted(true);
    assert_eq!(
        engine.playout(Some(&sound), &[]).unwrap(),
        Some(sound.clone())
    );

    // The stream volume ramps over one frame, then holds.
    engine.set_stream_volume(PeerVolume {
        gain_percent: 50,
        muted: false,
    });
    engine.playout(Some(&sound), &[]).unwrap();
    assert_eq!(
        engine.playout(Some(&sound), &[]).unwrap(),
        Some(vec![1_500; FRAME_SAMPLES_PER_CHANNEL])
    );

    // Deafened, nothing plays, the stream's sound neither.
    engine.set_deafened(true);
    assert_eq!(engine.playout(Some(&sound), &[]).unwrap(), None);
}

/// P-VOICE-FORWARDERS: one speaker heard over two links, as while a call
/// switches between mesh and forwarders, plays once; its home link leaving
/// moves it to the other without a gap.
#[test]
fn receivers_are_keyed_by_speaker_across_a_mesh_link_and_a_forwarder_link() {
    let (mesh, forwarder) = (VoiceLinkId::new(1), VoiceLinkId::new(2));
    let mut engine = engine();
    engine
        .add_link(mesh, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    engine
        .add_link(forwarder, VoiceLinkKind::Peer, binding(2), speaker(1))
        .unwrap();
    let mut remote = Remote::new(1);
    let mut heard = 0;
    for tick in 0..60_u64 {
        let frame = remote.frame(tick);
        if tick < 30 {
            engine.ingest(mesh, frame.clone(), timestamp(tick)).unwrap();
        }
        let copy = MediaDatagram {
            binding: binding(2),
            ..frame
        };
        engine.ingest(forwarder, copy, timestamp(tick)).unwrap();
        if tick == 30 {
            // The mesh link, the speaker's home, leaves.
            let metrics = engine.remove_link(mesh).unwrap().unwrap();
            assert_eq!(metrics.playout_frames, 30, "one frame per tick, never two");
            assert_eq!(metrics.packet_frames, 30);
            assert_eq!(metrics.lost_frames, 0);
        }
        if let Some(mix) = engine.playout(None, &[]).unwrap() {
            heard += 1;
            assert!(
                tick < 10 || tone_amplitude(&mix, 350) > 1_000.0,
                "tick {tick}"
            );
        }
    }
    assert_eq!(heard, 60, "the speaker plays on over the other link");

    // Its reports now go back on the link that still names it.
    let reports = engine.take_receiver_reports();
    assert!(reports.iter().all(|(link, _)| *link == forwarder));
    assert!(engine.remove_link(forwarder).unwrap().is_some());
    assert!(engine.take_receiver_reports().is_empty());
}

#[test]
fn a_duplicate_sequence_from_the_other_path_is_dropped() {
    let (first, second) = (VoiceLinkId::new(1), VoiceLinkId::new(2));
    let mut engine = engine();
    engine
        .add_link(first, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    engine
        .add_link(second, VoiceLinkKind::Peer, binding(2), speaker(1))
        .unwrap();
    let mut remote = Remote::new(1);
    for tick in 0..40_u64 {
        let frame = remote.frame(tick);
        let copy = MediaDatagram {
            binding: binding(2),
            ..frame.clone()
        };
        engine.ingest(first, frame, timestamp(tick)).unwrap();
        engine.ingest(second, copy, timestamp(tick)).unwrap();
        engine.playout(None, &[]).unwrap();
    }
    let reports = engine.take_receiver_reports();
    assert_eq!(reports.len(), 1, "one speaker, one report");
    assert_eq!(reports[0].0, first, "on its home link");
    let metrics = engine.remove_link(second).unwrap().unwrap();
    assert_eq!(metrics.playout_frames, 40);
    assert_eq!(metrics.packet_frames, 40);
    assert_eq!(metrics.lost_frames, 0);
}

#[test]
fn per_person_volume_follows_the_speaker_not_the_link() {
    // One person on two devices, each its own speaker, and another person.
    let links = [1, 2, 3].map(VoiceLinkId::new);
    let speakers = [
        speaker(1),
        VoiceSpeaker {
            account_id: account(1),
            device_id: DeviceId::from_bytes([2; 32]),
        },
        speaker(3),
    ];
    let mut engine = engine();
    let mut remotes = Vec::new();
    for ((link, speaker), marker) in links.iter().zip(speakers).zip(1_u8..) {
        engine
            .add_link(*link, VoiceLinkKind::Peer, binding(marker), speaker)
            .unwrap();
        remotes.push(Remote::new(marker));
    }
    engine.set_account_volume(
        account(1),
        PeerVolume {
            gain_percent: 100,
            muted: true,
        },
    );
    let mut amplitudes = [0.0; 3];
    for tick in 0..40_u64 {
        for (link, remote) in links.iter().zip(&mut remotes) {
            engine
                .ingest(*link, remote.frame(tick), timestamp(tick))
                .unwrap();
        }
        if let Some(mix) = engine.playout(None, &[]).unwrap().filter(|_| tick >= 10) {
            for (amplitude, marker) in amplitudes.iter_mut().zip(1_u32..) {
                *amplitude += tone_amplitude(&mix, 300 + marker * 50);
            }
        }
    }
    assert!(
        amplitudes[2] > 10_000.0,
        "the other person plays: {}",
        amplitudes[2]
    );
    for muted in &amplitudes[..2] {
        assert!(
            *muted < amplitudes[2] / 20.0,
            "both devices of the muted person are silent: {muted}"
        );
    }
}

/// P-VOICE-FORWARDERS: a speaker that only a forwarder's link carries plays
/// from it, and leaves once nothing of it came for ten seconds; the
/// forwarder, the link's own peer, stays with its link.
#[test]
fn a_forwarded_speaker_plays_from_its_forwarder_and_leaves_when_idle() {
    let forwarder = VoiceLinkId::new(1);
    let mut engine = engine();
    engine
        .add_link(forwarder, VoiceLinkKind::Peer, binding(9), speaker(9))
        .unwrap();
    let mut remote = Remote::new(1);
    let mut heard = 0.0;
    for tick in 0..30_u64 {
        engine
            .ingest_forwarded(forwarder, speaker(1), remote.frame(tick), timestamp(tick))
            .unwrap();
        if let Some(mix) = engine.playout(None, &[]).unwrap().filter(|_| tick >= 10) {
            heard += tone_amplitude(&mix, 350);
        }
    }
    assert!(heard > 10_000.0, "the forwarded speaker plays: {heard}");
    assert!(engine.has_speaker(speaker(1)));
    for _ in 0..FORWARDED_IDLE_TICKS {
        engine.playout(None, &[]).unwrap();
    }
    assert!(!engine.has_speaker(speaker(1)), "idle, it left");
    assert!(engine.has_speaker(speaker(9)), "the link's own peer stays");

    // One forgotten on purpose leaves at once; a link's peer never does.
    engine
        .ingest_forwarded(forwarder, speaker(2), remote.frame(30), timestamp(30))
        .unwrap();
    engine.forget_forwarded(speaker(2));
    engine.forget_forwarded(speaker(9));
    assert!(!engine.has_speaker(speaker(2)));
    assert!(engine.has_speaker(speaker(9)));
}

#[test]
fn the_last_encoded_frame_is_kept_for_signing_and_cleared_when_none_was() {
    let mut engine = engine();
    engine
        .encode_capture(&tone(440), None, timestamp(0), false)
        .unwrap();
    let first = engine.last_encoded().cloned().expect("a tone encodes");
    assert_eq!(first.sequence, 1);
    assert!(!first.voiced);
    assert!(first.level < 20, "a loud tone: {}", first.level);
    engine
        .encode_capture(&tone(440), None, timestamp(1), false)
        .unwrap();
    assert!(engine.last_encoded().is_some_and(|own| own.voiced));
    engine.set_muted(true);
    engine
        .encode_capture(&tone(440), None, timestamp(2), false)
        .unwrap();
    assert_eq!(engine.last_encoded(), None);
}

/// Code review P5 #1: a frame the speaker's buffer refuses is dropped; the link and the
/// speaker's next frames play on, direct or forwarded.
#[test]
fn a_refused_frame_is_dropped_and_the_link_plays_on() {
    let direct = VoiceLinkId::new(1);
    let forwarder = VoiceLinkId::new(2);
    let mut engine = engine();
    engine
        .add_link(direct, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    engine
        .add_link(forwarder, VoiceLinkKind::Peer, binding(9), speaker(9))
        .unwrap();
    let mut near = Remote::new(1);
    let mut far = Remote::new(2);
    let mut heard = 0.0;
    for tick in 0..30_u64 {
        let mut bad = near.frame(tick);
        bad.payload.clear();
        engine.ingest(direct, bad, timestamp(tick)).unwrap();
        let mut bad = far.frame(tick);
        bad.capture_timestamp_us = 0;
        engine
            .ingest_forwarded(forwarder, speaker(3), bad, timestamp(tick))
            .unwrap();
        engine
            .ingest(direct, near.frame(tick), timestamp(tick))
            .unwrap();
        engine
            .ingest_forwarded(forwarder, speaker(3), far.frame(tick), timestamp(tick))
            .unwrap();
        if let Some(mix) = engine.playout(None, &[]).unwrap().filter(|_| tick >= 10) {
            heard += tone_amplitude(&mix, 350);
        }
    }
    assert!(heard > 10_000.0, "both speakers play on: {heard}");
    assert!(engine.has_speaker(speaker(3)));
}

/// A link's end-of-call report gives the lowest bitrate the shared encoder ran at while that
/// link was up: loss another link had before it joined is not its own (swarm finding
/// `intensive_bitrate_dropped_on_jitter`, read from a session-wide minimum).
#[test]
fn a_links_lowest_bitrate_counts_only_while_it_was_up() {
    let (first, second) = (VoiceLinkId::new(1), VoiceLinkId::new(2));
    let mut engine = engine();
    engine
        .add_link(first, VoiceLinkKind::Peer, binding(1), speaker(1))
        .unwrap();
    let report = |highest_sequence: u64, lost_frames: u16| ReceiverReport {
        transport_epoch: EPOCH,
        highest_sequence,
        received_frames: 25 - lost_frames,
        lost_frames,
        late_frames: 0,
        jitter_ms: 5,
        queue_frames: 3,
        send_pressure_drops: 0,
        rtt_ms: 0,
        interval_ms: hub_audio::RECEIVER_REPORT_INTERVAL_MS,
    };
    let mut sequence = 0;
    // 20 % loss four reports running: three steps down.
    for _ in 0..4 {
        sequence += 25;
        engine
            .apply_receiver_report(first, report(sequence, 5))
            .unwrap();
    }
    let lowest = engine.encoder_settings().bitrate_bps;
    assert_eq!(lowest, hub_audio::INITIAL_BITRATE_BPS - 3 * 4_000);
    // Four clean seconds bring it back up four steps.
    for _ in 0..8 {
        sequence += 25;
        engine
            .apply_receiver_report(first, report(sequence, 0))
            .unwrap();
    }
    let joined_at = engine.encoder_settings().bitrate_bps;
    assert!(joined_at > lowest);

    engine
        .add_link(second, VoiceLinkKind::Peer, binding(2), speaker(2))
        .unwrap();
    engine.apply_receiver_report(second, report(25, 0)).unwrap();
    assert_eq!(engine.link_min_bitrate_bps(first), Some(lowest));
    assert_eq!(engine.link_min_bitrate_bps(second), Some(joined_at));
    assert_eq!(engine.link_min_bitrate_bps(VoiceLinkId::new(3)), None);
}

/// A capture frame's own reference reaches the echo canceller and only it; a frame without one is
/// compared with the ticks played, the silent ones included.
#[test]
fn the_echo_canceller_hears_the_frames_reference_or_every_tick() {
    let mut engine =
        VoiceEngine::new(VoiceProcessingConfig::default(), VoiceBitrate::default()).unwrap();
    let silence = vec![0; FRAME_SAMPLES_PER_CHANNEL];
    assert_eq!(
        engine.take_echo_report(),
        None,
        "no capture, nothing to say"
    );
    for tick in 0..10 {
        assert_eq!(engine.playout(None, &[]).unwrap(), None);
        engine
            .encode_capture(&silence, None, timestamp(tick), false)
            .unwrap();
    }
    let report = engine.take_echo_report().unwrap();
    assert_eq!(
        (report.frames, report.missing_blocks),
        (10, 0),
        "{report:?}"
    );
    assert_eq!(report.reference_percent, 0);

    let system = EchoReference::new(tone(500), true, 1);
    for tick in 10..20 {
        engine
            .encode_capture(&silence, Some(&system), timestamp(tick), false)
            .unwrap();
    }
    let report = engine.take_echo_report().unwrap();
    assert_eq!(
        (report.reference_percent, report.system_percent),
        (100, 100)
    );
    assert_eq!(report.dropped_blocks, 10);
}
